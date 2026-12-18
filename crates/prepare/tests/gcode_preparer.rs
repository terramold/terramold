//! The built-in preparer for G-code a person brings.

mod common;

use terramold_model::digest::sha256;
use terramold_prepare::limits::{Envelope, MachineProfile};
use terramold_prepare::{DesignInput, FailureReason, GcodePreparer, Preparer, Request};

fn request(dir: &std::path::Path, gcode: &str, digest: Option<String>) -> Request {
    let path = dir.join("part.nc");
    std::fs::write(&path, gcode).unwrap();
    Request {
        inputs: vec![DesignInput {
            name: "toolpath".into(),
            digest: digest.unwrap_or_else(|| sha256(gcode.as_bytes())),
            media_type: "text/x-gcode".into(),
            path,
        }],
        machine: MachineProfile {
            envelope: Envelope::from_size(300.0, 180.0, 45.0).with_z_below(-45.0),
            max_spindle_speed: Some(10000.0),
            ..MachineProfile::default()
        },
        material_preset: None,
        settings: serde_json::Value::Null,
        work_dir: dir.join("work"),
    }
}

#[test]
fn describes_itself_as_the_built_in_gcode_preparer() {
    let d = GcodePreparer.describe();
    assert_eq!(d.preparer_type, "gcode");
    assert!(d.accepts.contains(&"text/x-gcode".to_string()));
    assert_eq!(d.produces, vec!["text/x-gcode".to_string()]);
}

#[test]
fn a_valid_file_passes_through_with_bounds_and_estimates() {
    let dir = common::temp_dir("gcode-ok");
    let gcode = "G90\nM3 S9000\nG1 X60 Y30 Z-2 F600\n";
    let out = GcodePreparer.prepare(&request(&dir, gcode, None)).unwrap();
    assert_eq!(out.digest, sha256(gcode.as_bytes()));
    assert_eq!(std::fs::read_to_string(&out.output).unwrap(), gcode);
    assert_eq!(out.bounds.unwrap().max.x, 60.0);
    assert!(out.estimates.duration_seconds > 0.0);
    assert_eq!(out.preparer.preparer_type, "gcode");
}

#[test]
fn a_file_over_the_limits_fails_with_limit_exceeded() {
    let dir = common::temp_dir("gcode-limit");
    let err = GcodePreparer
        .prepare(&request(&dir, "G90\nM3 S12000\nG1 Y184 F100\n", None))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::LimitExceeded);
    assert!(err.message.contains("12000 rpm"), "{}", err.message);
}

#[test]
fn a_digest_mismatch_is_refused_before_reading_the_file() {
    let dir = common::temp_dir("gcode-digest");
    let wrong = sha256(b"something else");
    let err = GcodePreparer
        .prepare(&request(&dir, "G1 X1\n", Some(wrong)))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::DigestMismatch);
}

#[test]
fn other_media_types_are_unsupported() {
    let dir = common::temp_dir("gcode-media");
    let mut req = request(&dir, "solid x\n", None);
    req.inputs[0].media_type = "model/stl".into();
    assert_eq!(
        GcodePreparer.prepare(&req).unwrap_err().reason,
        FailureReason::UnsupportedInput
    );
}
