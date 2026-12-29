//! Running an existing slicer or CAM tool as a separate process.
//!
//! A [`ToolSpec`] describes how to call a tool from its command line, so any
//! tool with one can become a preparer without code: the built-in
//! [catalog](crate::catalog) covers common open tools and a site can add its
//! own. The tool runs in an empty work directory, with a cleared environment,
//! a time limit and a limit on the size of its output. It is never linked
//! into the agent, so its license stays its own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};
use terramold_model::digest;

use crate::version::Version;
use crate::{
    Description, Failure, FailureReason, Prepared, Preparer, PreparerId, Request, check,
    settings_digest,
};

/// How to call a tool. Arguments may hold these placeholders:
///
/// - `{input}`: the first design input; `{workDir}`: the work directory;
/// - `{output}`: the output file, or `{outputDir}`: a directory the tool
///   writes into, from which the single file it wrote is taken;
/// - `{settingsFile}`: the Job's settings, in the tool's own format;
/// - `{setting:NAME}`: the value of one setting, such as a printer profile;
/// - `{requestFile}`: the settings, material preset and machine profile as
///   one JSON document, for wrapper scripts;
/// - `{materialPreset}`: the material preset's name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    /// The preparer type, such as `orcaslicer` or `example.com/pcb2gcode`.
    #[serde(rename = "type")]
    pub preparer_type: String,
    /// The processes it serves.
    pub processes: Vec<String>,
    /// Media types it accepts.
    pub accepts: Vec<String>,
    /// The media type it produces.
    pub produces: String,
    /// The program, as a path or a name looked up in `PATH`.
    pub program: PathBuf,
    /// Arguments that make the program print its version.
    #[serde(default = "default_version_args")]
    pub version_args: Vec<String>,
    /// Arguments of a preparation run.
    pub args: Vec<String>,
    /// The extension of `{settingsFile}`, such as `json` or `ini`.
    #[serde(default = "default_settings_extension")]
    pub settings_extension: String,
    /// Names the tool uses for Terramold setting names, such as
    /// `nozzleDiameter` to `nozzle_diameter`. Values are passed unchanged.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub setting_names: BTreeMap<String, String>,
    /// The extension of `{output}`.
    #[serde(default = "default_output_extension")]
    pub output_extension: String,
    /// How long a run may take.
    #[serde(
        rename = "timeoutSeconds",
        default = "default_timeout",
        deserialize_with = "seconds",
        serialize_with = "as_seconds"
    )]
    pub timeout: Duration,
    /// The largest output accepted, in bytes.
    #[serde(default = "default_max_output")]
    pub max_output_bytes: u64,
    /// Whether the tool needs the network. Tools run without it unless they
    /// say so, so that a design cannot make a tool send anything out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub network: bool,
}

/// What keeps a tool off the network while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Isolation {
    /// The tool runs without network access: in its own network namespace
    /// on Linux, or in a sandbox profile that denies the network on macOS.
    NoNetwork,
    /// The tool asked for the network and has it.
    Network,
    /// This system cannot take the network away (Windows, or a Linux kernel
    /// without unprivileged user namespaces). The tool still runs in an
    /// empty work directory with a cleared environment and a time limit.
    Unavailable,
}

fn default_version_args() -> Vec<String> {
    vec!["--version".into()]
}
fn default_settings_extension() -> String {
    "json".into()
}
fn default_output_extension() -> String {
    "gcode".into()
}
fn default_timeout() -> Duration {
    Duration::from_secs(600)
}
fn default_max_output() -> u64 {
    512 * 1024 * 1024
}
fn seconds<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
    f64::deserialize(d).and_then(|s| {
        Duration::try_from_secs_f64(s).map_err(|e| serde::de::Error::custom(e.to_string()))
    })
}
fn as_seconds<S: serde::Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_f64(d.as_secs_f64())
}

/// A tool that cannot be used as a preparer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ToolError {
    /// The program is not installed.
    #[error("program {0} was not found")]
    NotFound(String),
}

/// A preparer that runs a tool described by a [`ToolSpec`].
#[derive(Debug, Clone)]
pub struct CommandPreparer {
    spec: ToolSpec,
    program: PathBuf,
    version: String,
    isolation: Isolation,
}

impl CommandPreparer {
    /// Finds the program and reads its version.
    pub fn new(spec: ToolSpec) -> Result<Self, ToolError> {
        let program = locate(&spec.program)
            .ok_or_else(|| ToolError::NotFound(spec.program.display().to_string()))?;
        let version = read_version(&program, &spec.version_args)
            .map_or_else(|| "unknown".to_string(), |v| v.to_string());
        let isolation = if spec.network {
            Isolation::Network
        } else if sandbox::available() {
            Isolation::NoNetwork
        } else {
            Isolation::Unavailable
        };
        Ok(CommandPreparer {
            spec,
            program,
            version,
            isolation,
        })
    }

    /// What keeps the tool off the network.
    pub fn isolation(&self) -> Isolation {
        self.isolation
    }

    /// The settings as the tool reads them: renamed to the tool's own
    /// names, and as `key = value` lines when the tool reads INI files.
    fn settings_text(&self, settings: &serde_json::Value) -> String {
        let serde_json::Value::Object(map) = settings else {
            return match settings {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Null => "{}".to_string(),
                other => other.to_string(),
            };
        };
        let renamed: serde_json::Map<String, serde_json::Value> = map
            .iter()
            .map(|(k, v)| {
                let name = self.spec.setting_names.get(k).unwrap_or(k);
                (name.clone(), v.clone())
            })
            .collect();
        if self.spec.settings_extension != "ini" {
            return serde_json::Value::Object(renamed).to_string();
        }
        let mut lines: Vec<String> = renamed
            .iter()
            .map(|(k, v)| match v {
                serde_json::Value::String(s) => format!("{k} = {s}"),
                other => format!("{k} = {other}"),
            })
            .collect();
        lines.sort();
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    /// The tool's description.
    pub fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    /// Runs the tool without checking its output against the machine's
    /// limits. Only for inspecting a tool; the agent always uses `prepare`.
    pub fn prepare_unchecked(&self, request: &Request) -> Result<Prepared, Failure> {
        if request.inputs.is_empty() {
            return Err(Failure::new(
                FailureReason::UnsupportedInput,
                "There is no input to prepare.",
            ));
        }
        for input in &request.inputs {
            if !self.spec.accepts.contains(&input.media_type) {
                return Err(Failure::new(
                    FailureReason::UnsupportedInput,
                    format!(
                        "{} does not accept {}.",
                        self.spec.preparer_type, input.media_type
                    ),
                ));
            }
        }
        let work = &request.work_dir;
        crate::reset_dir(work)?;
        let (in_dir, out_dir, tmp) = (work.join("in"), work.join("out"), work.join("tmp"));
        for dir in [&in_dir, &out_dir, &tmp] {
            std::fs::create_dir_all(dir).map_err(crate::io_failure)?;
        }
        let mut copied = Vec::new();
        for input in &request.inputs {
            let bytes = crate::read_verified(input)?;
            let file_name = input
                .path
                .file_name()
                .map_or_else(|| input.name.clone().into(), |n| n.to_os_string());
            let path = in_dir.join(file_name);
            std::fs::write(&path, bytes).map_err(crate::io_failure)?;
            copied.push(path);
        }
        let settings_file = work.join(format!("settings.{}", self.spec.settings_extension));
        let settings_text = self.settings_text(&request.settings);
        std::fs::write(&settings_file, settings_text).map_err(crate::io_failure)?;
        let request_file = work.join("request.json");
        let request_doc = serde_json::json!({
            "settings": request.settings,
            "materialPreset": request.material_preset,
            "machine": request.machine,
        });
        std::fs::write(&request_file, request_doc.to_string()).map_err(crate::io_failure)?;
        let extension = fill_settings(&self.spec.output_extension, &request.settings);
        if extension.is_empty() || !extension.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Failure::new(
                FailureReason::InvalidSettings,
                format!("The output extension {extension:?} is not a plain word."),
            ));
        }
        let output = out_dir.join(format!("output.{extension}"));

        let fill = |arg: &str| {
            arg.replace("{input}", &copied[0].to_string_lossy())
                .replace("{outputDir}", &out_dir.to_string_lossy())
                .replace("{output}", &output.to_string_lossy())
                .replace("{settingsFile}", &settings_file.to_string_lossy())
                .replace("{requestFile}", &request_file.to_string_lossy())
                .replace("{workDir}", &work.to_string_lossy())
                .replace(
                    "{materialPreset}",
                    request.material_preset.as_deref().unwrap_or(""),
                )
        };
        let fill = |arg: &str| fill_settings(&fill(arg), &request.settings);
        let args: Vec<String> = self.spec.args.iter().map(|a| fill(a)).collect();

        let stdout = std::fs::File::create(work.join("stdout.log")).map_err(crate::io_failure)?;
        let stderr = std::fs::File::create(work.join("stderr.log")).map_err(crate::io_failure)?;
        let mut command = match self.isolation {
            Isolation::NoNetwork => sandbox::command(&self.program),
            Isolation::Network | Isolation::Unavailable => Command::new(&self.program),
        };
        command
            .args(&args)
            .current_dir(work)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", work)
            .env("TMPDIR", &tmp)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr);
        isolate(&mut command);
        let status = run_with_timeout(&mut command, self.spec.timeout)?;
        let Some(status) = status else {
            return Err(Failure::new(
                FailureReason::ToolTimedOut,
                format!(
                    "{} ran for more than {} seconds and was stopped.",
                    self.spec.preparer_type,
                    self.spec.timeout.as_secs_f64()
                ),
            ));
        };
        if !status.success() {
            return Err(Failure::new(
                FailureReason::ToolFailed,
                format!(
                    "{} exited with {status}: {}",
                    self.spec.preparer_type,
                    log_tail(work)
                ),
            ));
        }
        let output = if self.spec.args.iter().any(|a| a.contains("{output}")) {
            output
        } else {
            single_file(&out_dir).ok_or_else(|| {
                Failure::new(
                    FailureReason::ToolFailed,
                    format!(
                        "{} did not write exactly one file: {}",
                        self.spec.preparer_type,
                        log_tail(work)
                    ),
                )
            })?
        };
        let size = std::fs::metadata(&output).map(|m| m.len()).map_err(|_| {
            Failure::new(
                FailureReason::ToolFailed,
                format!(
                    "{} wrote no output: {}",
                    self.spec.preparer_type,
                    log_tail(work)
                ),
            )
        })?;
        if size == 0 {
            return Err(Failure::new(
                FailureReason::ToolFailed,
                format!("{} wrote an empty output.", self.spec.preparer_type),
            ));
        }
        if size > self.spec.max_output_bytes {
            return Err(Failure::new(
                FailureReason::ToolFailed,
                format!(
                    "The output is {size} bytes, more than the limit of {} bytes.",
                    self.spec.max_output_bytes
                ),
            ));
        }
        let bytes = std::fs::read(&output).map_err(crate::io_failure)?;
        Ok(Prepared {
            output,
            digest: digest::sha256(&bytes),
            media_type: self.spec.produces.clone(),
            size_bytes: size,
            preparer: PreparerId {
                preparer_type: self.spec.preparer_type.clone(),
                version: self.version.clone(),
            },
            settings_digest: settings_digest(request),
            estimates: Default::default(),
            bounds: None,
            warnings: Vec::new(),
        })
    }
}

impl Preparer for CommandPreparer {
    fn describe(&self) -> Description {
        Description {
            preparer_type: self.spec.preparer_type.clone(),
            version: self.version.clone(),
            processes: self.spec.processes.clone(),
            accepts: self.spec.accepts.clone(),
            produces: vec![self.spec.produces.clone()],
        }
    }

    fn prepare(&self, request: &Request) -> Result<Prepared, Failure> {
        let prepared = self.prepare_unchecked(request)?;
        check(prepared, &request.machine)
    }
}

fn locate(program: &Path) -> Option<PathBuf> {
    if program.components().count() > 1 {
        return program.is_file().then(|| program.to_path_buf());
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn read_version(program: &Path, args: &[String]) -> Option<Version> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = spawn(&mut command).ok()?;
    let out = child.wait_with_output().ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Version::find_in(&text)
}

/// Starts `command`. A tool that was just written may still be open for
/// writing in a process another thread is forking; Linux then refuses to
/// run it for a moment, so a few short retries ride that out.
fn spawn(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            other => return other,
        }
    }
}

/// Runs `command`, killing it after `timeout`. `None` means it timed out.
fn run_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<Option<std::process::ExitStatus>, Failure> {
    let mut child = spawn(command).map_err(|e| {
        Failure::new(
            FailureReason::ToolFailed,
            format!("The tool could not start: {e}."),
        )
    })?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(Some(status)),
            Ok(None) if started.elapsed() >= timeout => {
                kill_group(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Ok(None);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => {
                return Err(Failure::new(
                    FailureReason::ToolFailed,
                    format!("The tool could not be watched: {e}."),
                ));
            }
        }
    }
}

/// Starts the tool in its own process group, so that stopping it also stops
/// the programs it started.
#[cfg(unix)]
fn isolate(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

#[cfg(not(unix))]
fn isolate(_command: &mut Command) {}

/// Running a program without network access.
///
/// On Linux the program runs in a new user and network namespace, which
/// holds only a loopback interface; `unshare` replaces itself with the
/// program, so the process group and the time limit work as before. On
/// macOS it runs under `sandbox-exec` with a profile that denies the
/// network. Both are checked once, by running `true` the same way.
mod sandbox {
    use std::path::Path;
    use std::process::Command;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    use std::process::Stdio;
    use std::sync::OnceLock;

    #[cfg(target_os = "linux")]
    const WRAPPER: (&str, &[&str]) = ("unshare", &["--user", "--map-root-user", "--net", "--"]);
    #[cfg(target_os = "macos")]
    const WRAPPER: (&str, &[&str]) = (
        "/usr/bin/sandbox-exec",
        &["-p", "(version 1)(allow default)(deny network*)", "--"],
    );

    /// Whether programs can be run without the network here.
    pub(super) fn available() -> bool {
        static AVAILABLE: OnceLock<bool> = OnceLock::new();
        *AVAILABLE.get_or_init(probe)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn probe() -> bool {
        let (wrapper, args) = WRAPPER;
        Command::new(wrapper)
            .args(args)
            .arg("true")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn probe() -> bool {
        false
    }

    /// A command that runs `program` without the network.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn command(program: &Path) -> Command {
        let (wrapper, args) = WRAPPER;
        let mut command = Command::new(wrapper);
        command.args(args).arg(program);
        command
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn command(program: &Path) -> Command {
        Command::new(program)
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    let _ = Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(unix))]
fn kill_group(_pid: u32) {}

fn single_file(dir: &Path) -> Option<PathBuf> {
    let mut files = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file());
    let first = files.next()?;
    files.next().is_none().then_some(first)
}

/// The last lines the tool wrote, to explain a failure.
fn log_tail(work: &Path) -> String {
    let mut text = String::new();
    for name in ["stderr.log", "stdout.log"] {
        if let Ok(t) = std::fs::read_to_string(work.join(name)) {
            text.push_str(t.trim());
            text.push(' ');
        }
    }
    let text = text.trim();
    if text.is_empty() {
        return "it printed nothing.".into();
    }
    let chars: Vec<char> = text.chars().collect();
    let start = chars.len().saturating_sub(500);
    chars[start..].iter().collect()
}

/// Replaces each `{setting:NAME}` with the value of the setting `NAME`, or
/// with nothing when the settings do not hold it.
fn fill_settings(arg: &str, settings: &serde_json::Value) -> String {
    let mut out = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find("{setting:") {
        let Some(len) = rest[start..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        let name = &rest[start + "{setting:".len()..start + len];
        match settings.get(name) {
            Some(serde_json::Value::String(s)) => out.push_str(s),
            Some(serde_json::Value::Null) | None => {}
            Some(other) => out.push_str(&other.to_string()),
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out
}
