//! Where the tools that preparers run come from (section 8.7 of the
//! specification).
//!
//! Terramold ships no tool. [`resolve`] finds one in this order: a tool
//! already installed on the site, then, if the site allows downloads, the
//! tool's official [`Release`], downloaded on demand, checked against a
//! digest the agent trusts and kept in the agent's own tools directory. A
//! downloaded tool runs exactly like an installed one: as a separate
//! process, with the same limits.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use terramold_model::digest;

use crate::{CommandPreparer, ToolError, ToolSpec};

/// The largest tool download accepted, in bytes.
pub const MAX_DOWNLOAD_BYTES: u64 = 1024 * 1024 * 1024;

/// The official release of a tool, from a list the site trusts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    /// The preparer type it serves, such as `orcaslicer`.
    #[serde(rename = "type")]
    pub preparer_type: String,
    /// Its version.
    pub version: String,
    /// Where the tool's own project publishes it. Only `https` is accepted.
    pub url: String,
    /// The `sha256:` digest of the download.
    pub digest: String,
    /// The name to save the program under.
    pub file_name: String,
}

/// Downloads bytes from a URL.
pub trait Fetch {
    /// The body at `url`, refusing more than `max_bytes`.
    fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
}

/// Downloads over HTTPS.
#[derive(Debug, Clone)]
pub struct HttpFetch {
    agent: ureq::Agent,
}

impl HttpFetch {
    /// A client that gives up after `timeout`.
    pub fn new(timeout: Duration) -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build()
            .into();
        Self { agent }
    }
}

impl Fetch for HttpFetch {
    fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        let mut response = self.agent.get(url).call().map_err(|e| e.to_string())?;
        response
            .body_mut()
            .with_config()
            .limit(max_bytes)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
}

/// Why a tool could not be installed.
#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    /// The site does not allow downloads.
    #[error("downloading {0} is not allowed on this site")]
    NotAllowed(String),
    /// The release is not served over HTTPS.
    #[error("{0} is not an https URL")]
    InsecureUrl(String),
    /// The release names a path that would leave the tools directory.
    #[error("release {0} names an unsafe path")]
    UnsafePath(String),
    /// The download failed.
    #[error("downloading {url} failed: {message}")]
    Download {
        /// What was downloaded.
        url: String,
        /// Why it failed.
        message: String,
    },
    /// The download is not the release the site trusts.
    #[error("the download has digest {actual}, not the trusted {expected}")]
    DigestMismatch {
        /// The trusted digest.
        expected: String,
        /// The digest of what was downloaded.
        actual: String,
    },
    /// The tools directory could not be written.
    #[error("installing the tool failed: {0}")]
    Io(String),
}

/// Installs official tool releases into the agent's own tools directory.
pub struct Installer<'a> {
    dir: PathBuf,
    allowed: bool,
    fetch: &'a dyn Fetch,
}

impl<'a> Installer<'a> {
    /// Installs into `dir`, downloading only when the site `allowed` it.
    pub fn new(dir: PathBuf, allowed: bool, fetch: &'a dyn Fetch) -> Self {
        Self {
            dir,
            allowed,
            fetch,
        }
    }

    /// The installed program of `release`, downloading and verifying it
    /// the first time.
    pub fn install(&self, release: &Release) -> Result<PathBuf, InstallError> {
        if !self.allowed {
            return Err(InstallError::NotAllowed(release.preparer_type.clone()));
        }
        if !release.url.starts_with("https://") {
            return Err(InstallError::InsecureUrl(release.url.clone()));
        }
        let path = self.path_of(release)?;
        if let Ok(bytes) = std::fs::read(&path)
            && digest::matches(&bytes, &release.digest)
        {
            return Ok(path);
        }
        let bytes = self
            .fetch
            .fetch(&release.url, MAX_DOWNLOAD_BYTES)
            .map_err(|message| InstallError::Download {
                url: release.url.clone(),
                message,
            })?;
        if !digest::matches(&bytes, &release.digest) {
            return Err(InstallError::DigestMismatch {
                expected: release.digest.clone(),
                actual: digest::sha256(&bytes),
            });
        }
        write_program(&path, &bytes).map_err(|e| InstallError::Io(e.to_string()))?;
        Ok(path)
    }

    fn path_of(&self, release: &Release) -> Result<PathBuf, InstallError> {
        let unsafe_path = || InstallError::UnsafePath(release.preparer_type.clone());
        let relative = Path::new(&release.preparer_type)
            .join(&release.version)
            .join(&release.file_name);
        let plain = relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
        if !plain || release.file_name.contains('/') || release.version.contains('/') {
            return Err(unsafe_path());
        }
        Ok(self.dir.join(relative))
    }
}

fn write_program(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&partial, path)
}

/// Why no tool could be found for a preparer.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    /// The tool is not installed and could not be downloaded.
    #[error(transparent)]
    Tool(#[from] ToolError),
    /// The tool is not installed and its download failed.
    #[error("{tool}, and {install}")]
    Install {
        /// Why the installed tool was not found.
        tool: ToolError,
        /// Why the download failed.
        install: InstallError,
    },
}

/// The preparer for `spec`: the installed tool if there is one, otherwise
/// the first of `releases` for its type, installed by `installer`.
pub fn resolve(
    spec: ToolSpec,
    installer: Option<&Installer<'_>>,
    releases: &[Release],
) -> Result<CommandPreparer, ResolveError> {
    let missing = match CommandPreparer::new(spec.clone()) {
        Ok(preparer) => return Ok(preparer),
        Err(error) => error,
    };
    let release = releases
        .iter()
        .find(|r| r.preparer_type == spec.preparer_type);
    let (Some(installer), Some(release)) = (installer, release) else {
        return Err(missing.into());
    };
    let program = installer
        .install(release)
        .map_err(|install| ResolveError::Install {
            tool: missing.clone(),
            install,
        })?;
    let mut spec = spec;
    spec.program = program;
    Ok(CommandPreparer::new(spec)?)
}
