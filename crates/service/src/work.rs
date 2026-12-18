//! Turns a planned Job into one the agent can run. A recipe file is
//! fetched, checked against its digest and prepared for the machine first
//! (sections 8.2 and 8.7 of the specification).

use std::path::Path;

use terramold_batch::{PlannedInput, PlannedJob};
use terramold_model::{Input, Job, digest};
use terramold_prepare::limits::MachineProfile;
use terramold_prepare::version::VersionReq;
use terramold_prepare::{DesignInput, Prepared, Registry, Request};

/// Fetches the files Jobs name.
pub trait Files {
    /// The bytes of `input`, unchecked.
    fn fetch(&self, input: &Input) -> Result<Vec<u8>, String>;
}

/// Fetches files from the web. Only `https` addresses are fetched, and no
/// file larger than [`HttpFiles::MAX_BYTES`].
#[derive(Debug)]
pub struct HttpFiles {
    agent: ureq::Agent,
}

impl HttpFiles {
    /// The largest file fetched, in bytes.
    pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
}

impl Default for HttpFiles {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(600)))
            .build()
            .into();
        Self { agent }
    }
}

impl Files for HttpFiles {
    fn fetch(&self, input: &Input) -> Result<Vec<u8>, String> {
        if !input.uri.starts_with("https://") {
            return Err(format!("only https files are fetched, not {}", input.uri));
        }
        let mut response = self
            .agent
            .get(&input.uri)
            .call()
            .map_err(|e| e.to_string())?;
        response
            .body_mut()
            .with_config()
            .limit(Self::MAX_BYTES)
            .read_to_vec()
            .map_err(|e| e.to_string())
    }
}

/// Why a planned Job cannot run.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkError {
    /// The file could not be fetched.
    #[error("cannot fetch the file: {0}")]
    Fetch(String),
    /// The file does not match its digest.
    #[error("the file does not match its digest")]
    DigestMismatch,
    /// The recipe names a version requirement that cannot be read.
    #[error("the preparer version {0:?} cannot be read")]
    InvalidVersion(String),
    /// No preparer of the type and version is on this site.
    #[error("no preparer {0} on this site")]
    NoPreparer(String),
    /// The preparer failed or its output exceeds the machine's limits.
    #[error("{reason}: {message}")]
    Prepare {
        /// The reason, such as `LimitExceeded`.
        reason: String,
        /// A sentence for the operator.
        message: String,
    },
    /// A file could not be written or read in the work directory.
    #[error("work directory: {0}")]
    Io(String),
}

/// A Job ready to submit, with its input.
#[derive(Debug, Clone)]
pub struct Ready {
    /// The Job, whose input is what the machine runs.
    pub job: Job,
    /// The input's bytes, to add to the site under the input's URI.
    pub bytes: Vec<u8>,
    /// The preparation, when the agent prepared the input.
    pub prepared: Option<Prepared>,
}

fn io(e: std::io::Error) -> WorkError {
    WorkError::Io(e.to_string())
}

fn fetch_checked(files: &dyn Files, input: &Input) -> Result<Vec<u8>, WorkError> {
    let bytes = files.fetch(input).map_err(WorkError::Fetch)?;
    if !digest::matches(&bytes, &input.digest) {
        return Err(WorkError::DigestMismatch);
    }
    Ok(bytes)
}

/// Makes `planned` runnable on `machine`, preparing its recipe file in
/// `work_dir` when it is not prepared yet.
pub fn materialize(
    planned: &PlannedJob,
    files: &dyn Files,
    registry: &Registry,
    machine: &MachineProfile,
    work_dir: &Path,
) -> Result<Ready, WorkError> {
    let PlannedInput::Prepare {
        file,
        preparer,
        version,
        material_preset,
        settings,
    } = &planned.input
    else {
        let PlannedInput::Prepared(input) = &planned.input else {
            unreachable!("PlannedInput has two variants")
        };
        let bytes = fetch_checked(files, input)?;
        return Ok(Ready {
            job: planned.to_job(),
            bytes,
            prepared: None,
        });
    };
    let req = match version {
        Some(text) => {
            Some(VersionReq::parse(text).map_err(|_| WorkError::InvalidVersion(text.clone()))?)
        }
        None => None,
    };
    let tool = registry
        .find(preparer, req.as_ref())
        .ok_or_else(|| WorkError::NoPreparer(preparer.clone()))?;
    let bytes = fetch_checked(files, file)?;

    let design_dir = work_dir.join("design");
    std::fs::create_dir_all(&design_dir).map_err(io)?;
    let design = design_dir.join(safe_name(&file.name));
    std::fs::write(&design, &bytes).map_err(io)?;
    let request = Request {
        inputs: vec![DesignInput {
            name: safe_name(&file.name),
            path: design,
            digest: file.digest.clone(),
            media_type: file.media_type.clone(),
        }],
        machine: machine.clone(),
        material_preset: material_preset.clone(),
        settings: serde_json::Value::Object(settings.clone()),
        work_dir: work_dir.join("out"),
    };
    let prepared = tool.prepare(&request).map_err(|f| WorkError::Prepare {
        reason: f.reason.as_str().into(),
        message: f.message,
    })?;
    let output = std::fs::read(&prepared.output).map_err(io)?;
    let input = Input::new(
        &file.name,
        &format!("prepared:{}/{}", planned.name, prepared.digest),
        &prepared.digest,
        &prepared.media_type,
    );
    let mut job = planned.to_job();
    job.input = input;
    Ok(Ready {
        job,
        bytes: output,
        prepared: Some(prepared),
    })
}

/// A file name made only of safe characters, so a name cannot leave the
/// work directory.
fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.');
    if trimmed.is_empty() {
        "design".into()
    } else {
        trimmed.into()
    }
}
