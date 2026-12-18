//! Preparers that turn designs into machine inputs.
//!
//! This crate implements section 8 of the
//! [specification](https://github.com/terramold/spec) and its ADR 0008.
//! Terramold does not slice or generate toolpaths itself: a [`Preparer`]
//! either validates G-code a person brings ([`GcodePreparer`]) or runs an
//! existing open tool, such as a slicer or a CAM program, as a separate
//! process ([`CommandPreparer`]). Every output that is G-code is then
//! checked against the machine's limits, whoever produced it.

pub mod catalog;
pub mod command;
pub mod gcode;
pub mod install;
pub mod limits;
pub mod version;

use std::path::{Path, PathBuf};

use serde::Serialize;
use terramold_model::digest;

pub use command::{CommandPreparer, ToolError, ToolSpec};
use gcode::Bounds;
use limits::{MachineProfile, Violation};
use version::{Version, VersionReq};

/// The media type of G-code.
pub const GCODE: &str = "text/x-gcode";

/// A design input, already downloaded next to the agent.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignInput {
    /// The input's name in the Job.
    pub name: String,
    /// Where the file is.
    pub path: PathBuf,
    /// The digest the Job declares, which the preparer verifies.
    pub digest: String,
    /// The media type the Job declares.
    pub media_type: String,
}

/// What to prepare and for which machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The design inputs.
    pub inputs: Vec<DesignInput>,
    /// The target machine.
    pub machine: MachineProfile,
    /// A material preset known to the site, such as `mdf-3mm`.
    pub material_preset: Option<String>,
    /// Preparer settings, in the wrapped tool's own format.
    pub settings: serde_json::Value,
    /// A directory the preparer owns for this request; it is emptied first.
    pub work_dir: PathBuf,
}

/// What a preparer is and does, as returned by `Describe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    /// The preparer type, such as `svg2gcode`.
    pub preparer_type: String,
    /// The version of the wrapped tool.
    pub version: String,
    /// The processes it serves, such as `laser`.
    pub processes: Vec<String>,
    /// Media types it accepts.
    pub accepts: Vec<String>,
    /// Media types it produces.
    pub produces: Vec<String>,
}

/// Which preparer produced an output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PreparerId {
    /// The preparer type.
    #[serde(rename = "type")]
    pub preparer_type: String,
    /// The version of the wrapped tool.
    pub version: String,
}

/// Estimates of the work an output commands.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Estimates {
    /// Estimated duration in seconds, from distances and feed rates.
    pub duration_seconds: f64,
}

/// A machine input produced by a preparer.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    /// Where the output is, inside the request's work directory.
    pub output: PathBuf,
    /// The output's digest.
    pub digest: String,
    /// The output's media type.
    pub media_type: String,
    /// The output's size.
    pub size_bytes: u64,
    /// The preparer and tool version.
    pub preparer: PreparerId,
    /// The digest of the settings and material preset.
    pub settings_digest: String,
    /// Estimates, when the output is G-code.
    pub estimates: Estimates,
    /// The box the motion stays in, when the output is G-code.
    pub bounds: Option<Bounds>,
    /// Warnings for the operator.
    pub warnings: Vec<String>,
}

/// Why preparation failed, as named in section 8.2.2 of the specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureReason {
    /// The preparer does not accept the input's media type.
    UnsupportedInput,
    /// The settings are not valid for the preparer.
    InvalidSettings,
    /// An input does not match its digest.
    DigestMismatch,
    /// The wrapped tool failed or produced no usable output.
    ToolFailed,
    /// The wrapped tool ran past its time limit.
    ToolTimedOut,
    /// The output would exceed a safety limit of the machine.
    LimitExceeded,
}

impl FailureReason {
    /// The reason as written in a Job's status.
    pub fn as_str(self) -> &'static str {
        match self {
            FailureReason::UnsupportedInput => "UnsupportedInput",
            FailureReason::InvalidSettings => "InvalidSettings",
            FailureReason::DigestMismatch => "DigestMismatch",
            FailureReason::ToolFailed => "ToolFailed",
            FailureReason::ToolTimedOut => "ToolTimedOut",
            FailureReason::LimitExceeded => "LimitExceeded",
        }
    }
}

/// A failed preparation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{}: {message}", reason.as_str())]
pub struct Failure {
    /// The reason.
    pub reason: FailureReason,
    /// A sentence for the operator.
    pub message: String,
}

impl Failure {
    /// A failure with a reason and a message.
    pub fn new(reason: FailureReason, message: impl Into<String>) -> Self {
        Failure {
            reason,
            message: message.into(),
        }
    }
}

/// Turns designs into machine inputs (section 8.2 of the specification).
pub trait Preparer: Send + Sync {
    /// What the preparer is and does.
    fn describe(&self) -> Description;

    /// Prepares the request, checking the output against the machine's limits.
    fn prepare(&self, request: &Request) -> Result<Prepared, Failure>;
}

/// The preparers a site has, found by type and version.
#[derive(Default)]
pub struct Registry {
    preparers: Vec<Box<dyn Preparer>>,
}

impl Registry {
    /// Adds a preparer.
    pub fn add(&mut self, preparer: Box<dyn Preparer>) {
        self.preparers.push(preparer);
    }

    /// Describes every preparer, so a console can offer only those.
    pub fn describe_all(&self) -> Vec<Description> {
        self.preparers.iter().map(|p| p.describe()).collect()
    }

    /// The preparer of `preparer_type` whose version satisfies `req`. A
    /// preparer whose version cannot be read never satisfies a requirement.
    pub fn find(&self, preparer_type: &str, req: Option<&VersionReq>) -> Option<&dyn Preparer> {
        self.preparers
            .iter()
            .map(AsRef::as_ref)
            .filter(|p| p.describe().preparer_type == preparer_type)
            .find(|p| match req {
                None => true,
                Some(req) => Version::parse(&p.describe().version).is_some_and(|v| req.matches(&v)),
            })
    }
}

/// The built-in preparer for G-code a person brings: it only validates it.
#[derive(Debug, Clone, Copy, Default)]
pub struct GcodePreparer;

impl Preparer for GcodePreparer {
    fn describe(&self) -> Description {
        Description {
            preparer_type: "gcode".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            processes: vec!["fdm".into(), "laser".into(), "cnc".into()],
            accepts: vec![GCODE.into()],
            produces: vec![GCODE.into()],
        }
    }

    fn prepare(&self, request: &Request) -> Result<Prepared, Failure> {
        let [input] = request.inputs.as_slice() else {
            return Err(Failure::new(
                FailureReason::UnsupportedInput,
                "The gcode preparer takes exactly one input.",
            ));
        };
        if input.media_type != GCODE {
            return Err(Failure::new(
                FailureReason::UnsupportedInput,
                format!("The gcode preparer does not accept {}.", input.media_type),
            ));
        }
        let bytes = read_verified(input)?;
        reset_dir(&request.work_dir)?;
        let output = request.work_dir.join(format!("{}.gcode", input.name));
        std::fs::write(&output, &bytes).map_err(io_failure)?;
        let prepared = Prepared {
            output,
            digest: input.digest.clone(),
            media_type: GCODE.into(),
            size_bytes: bytes.len() as u64,
            preparer: PreparerId {
                preparer_type: "gcode".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            settings_digest: settings_digest(request),
            estimates: Estimates::default(),
            bounds: None,
            warnings: Vec::new(),
        };
        check(prepared, &request.machine)
    }
}

/// Analyzes a G-code output, fills in its bounds and estimates, and refuses
/// it when it exceeds a limit of the machine (section 8.4).
pub fn check(mut prepared: Prepared, machine: &MachineProfile) -> Result<Prepared, Failure> {
    if prepared.media_type != GCODE {
        return Ok(prepared);
    }
    let bytes = std::fs::read(&prepared.output).map_err(io_failure)?;
    let text = String::from_utf8_lossy(&bytes);
    let analysis = gcode::analyze(&text);
    let violations = machine.check(&analysis);
    if !violations.is_empty() {
        return Err(Failure::new(
            FailureReason::LimitExceeded,
            Violation::describe_all(&violations),
        ));
    }
    prepared.bounds = analysis.bounds;
    prepared.estimates.duration_seconds = analysis.duration_seconds;
    Ok(prepared)
}

/// The digest of the settings and material preset of a request.
pub fn settings_digest(request: &Request) -> String {
    let doc = serde_json::json!({
        "materialPreset": request.material_preset,
        "settings": request.settings,
    });
    digest::sha256(doc.to_string().as_bytes())
}

fn read_verified(input: &DesignInput) -> Result<Vec<u8>, Failure> {
    let bytes = std::fs::read(&input.path).map_err(io_failure)?;
    if !digest::matches(&bytes, &input.digest) {
        return Err(Failure::new(
            FailureReason::DigestMismatch,
            format!("Input {} does not match its digest.", input.name),
        ));
    }
    Ok(bytes)
}

fn reset_dir(dir: &Path) -> Result<(), Failure> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(io_failure)?;
    }
    std::fs::create_dir_all(dir).map_err(io_failure)
}

fn io_failure(e: std::io::Error) -> Failure {
    Failure::new(FailureReason::ToolFailed, format!("File error: {e}."))
}
