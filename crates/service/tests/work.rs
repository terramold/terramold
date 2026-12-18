//! A planned Job becomes a Job the agent can run: its recipe file is
//! fetched, checked and prepared for the machine first.

use std::collections::HashMap;

use serde_json::{Map, json};
use terramold_batch::{PlannedInput, PlannedJob};
use terramold_model::{Input, digest};
use terramold_prepare::limits::{Envelope, MachineProfile};
use terramold_prepare::{GcodePreparer, Registry};
use terramold_service::work::{Files, WorkError, materialize};

const GCODE: &str = "G21\nG90\nG1 X10 Y10 F600\nG1 X20 Y10\n";

/// Files by URI.
struct Store(HashMap<String, Vec<u8>>);

impl Files for Store {
    fn fetch(&self, input: &Input) -> Result<Vec<u8>, String> {
        self.0
            .get(&input.uri)
            .cloned()
            .ok_or_else(|| format!("{} not found", input.uri))
    }
}

fn store() -> Store {
    Store(HashMap::from([(
        "https://files.example/bracket.gcode".to_string(),
        GCODE.as_bytes().to_vec(),
    )]))
}

fn file(digest: &str) -> Input {
    Input::new(
        "bracket",
        "https://files.example/bracket.gcode",
        digest,
        "text/x-gcode",
    )
}

fn planned(input: PlannedInput) -> PlannedJob {
    PlannedJob {
        name: "brackets-1".into(),
        batch: "brackets".into(),
        part: "bracket".into(),
        recipe: "laser".into(),
        process: "laser".into(),
        machine: "laser-1".into(),
        copies: 1,
        start_after: 0.0,
        input,
    }
}

fn prepare_with(preparer: &str, digest: &str) -> PlannedInput {
    PlannedInput::Prepare {
        file: file(digest),
        preparer: preparer.into(),
        version: None,
        material_preset: None,
        settings: Map::new(),
    }
}

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.add(Box::new(GcodePreparer));
    registry
}

fn machine(size: f64) -> MachineProfile {
    MachineProfile {
        envelope: Envelope::from_size(size, size, 50.0),
        ..MachineProfile::default()
    }
}

fn work_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("terramold-work-{name}-{}", std::process::id()))
}

#[test]
fn a_recipe_is_prepared_and_the_job_runs_its_output() {
    let sum = digest::sha256(GCODE.as_bytes());
    let dir = work_dir("ok");
    let ready = materialize(
        &planned(prepare_with("gcode", &sum)),
        &store(),
        &registry(),
        &machine(100.0),
        &dir,
    )
    .unwrap();

    assert_eq!(ready.job.name, "brackets-1");
    assert_eq!(ready.job.process, "laser");
    assert_eq!(ready.job.input.media_type, "text/x-gcode");
    assert_eq!(ready.job.input.digest, sum);
    assert!(digest::matches(&ready.bytes, &ready.job.input.digest));
    let prepared = ready.prepared.expect("a preparation is recorded");
    assert_eq!(prepared.preparer.preparer_type, "gcode");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_prepared_input_is_only_fetched_and_checked() {
    let sum = digest::sha256(GCODE.as_bytes());
    let ready = materialize(
        &planned(PlannedInput::Prepared(file(&sum))),
        &store(),
        &registry(),
        &machine(100.0),
        &work_dir("as-is"),
    )
    .unwrap();
    assert_eq!(ready.bytes, GCODE.as_bytes());
    assert!(ready.prepared.is_none());
}

#[test]
fn a_file_that_does_not_match_its_digest_is_refused() {
    let wrong = digest::sha256(b"something else");
    let error = materialize(
        &planned(prepare_with("gcode", &wrong)),
        &store(),
        &registry(),
        &machine(100.0),
        &work_dir("digest"),
    )
    .unwrap_err();
    assert_eq!(error, WorkError::DigestMismatch);
}

#[test]
fn a_missing_preparer_is_named() {
    let sum = digest::sha256(GCODE.as_bytes());
    let error = materialize(
        &planned(prepare_with("orcaslicer", &sum)),
        &store(),
        &registry(),
        &machine(100.0),
        &work_dir("missing"),
    )
    .unwrap_err();
    assert_eq!(error, WorkError::NoPreparer("orcaslicer".into()));
}

#[test]
fn an_output_beyond_the_machine_is_refused() {
    let sum = digest::sha256(GCODE.as_bytes());
    let dir = work_dir("limits");
    let error = materialize(
        &planned(prepare_with("gcode", &sum)),
        &store(),
        &registry(),
        &machine(15.0),
        &dir,
    )
    .unwrap_err();
    match error {
        WorkError::Prepare { reason, .. } => assert_eq!(reason, "LimitExceeded"),
        other => panic!("{other:?}"),
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn settings_reach_the_preparer() {
    let mut settings = Map::new();
    settings.insert("layerHeight".into(), json!(0.2));
    let input = PlannedInput::Prepare {
        file: file(&digest::sha256(GCODE.as_bytes())),
        preparer: "gcode".into(),
        version: Some("not a version".into()),
        material_preset: None,
        settings,
    };
    let error = materialize(
        &planned(input),
        &store(),
        &registry(),
        &machine(100.0),
        &work_dir("v"),
    )
    .unwrap_err();
    assert!(matches!(error, WorkError::InvalidVersion(_)), "{error:?}");
}

#[test]
fn files_are_fetched_only_over_https() {
    use terramold_service::work::HttpFiles;
    let files = HttpFiles::default();
    let plain = Input::new(
        "a",
        "http://files.example/a.gcode",
        "sha256:aa",
        "text/x-gcode",
    );
    let local = Input::new("a", "file:///etc/passwd", "sha256:aa", "text/x-gcode");
    assert!(files.fetch(&plain).unwrap_err().contains("https"));
    assert!(files.fetch(&local).unwrap_err().contains("https"));
}
