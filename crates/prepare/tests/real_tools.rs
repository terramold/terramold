//! Preparers against real tools, when they are installed.
//!
//! These tests are ignored by default because CI does not install slicers or
//! CAM tools. Run them with `cargo test -p terramold-prepare -- --ignored`
//! after installing the tool, for example `cargo install svg2gcode-cli@0.0.17 --locked`.
#![cfg(unix)]

mod common;

use terramold_model::digest::sha256;
use terramold_prepare::limits::{Envelope, MachineProfile};
use terramold_prepare::{CommandPreparer, DesignInput, Preparer, Request, catalog};

#[test]
#[ignore = "needs svg2gcode installed"]
fn svg2gcode_cuts_a_rectangle_inside_the_laser_bed() {
    let spec = catalog::built_in()
        .into_iter()
        .find(|s| s.preparer_type == "svg2gcode")
        .unwrap();
    let preparer = CommandPreparer::new(spec).expect("svg2gcode on PATH");
    let dir = common::temp_dir("real-svg2gcode");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="110mm" viewBox="0 0 200 110"><rect x="10" y="10" width="180" height="90" fill="none" stroke="red"/></svg>"#;
    let path = dir.join("sign.svg");
    std::fs::write(&path, svg).unwrap();
    let request = Request {
        inputs: vec![DesignInput {
            name: "design".into(),
            path,
            digest: sha256(svg.as_bytes()),
            media_type: catalog::SVG.into(),
        }],
        machine: MachineProfile {
            envelope: Envelope::from_size(400.0, 300.0, 1.0),
            laser_max_s: Some(1000.0),
            max_power_fraction: Some(1.0),
            ..MachineProfile::default()
        },
        material_preset: Some("mdf-3mm".into()),
        settings: serde_json::json!({
            "conversion": { "tolerance": 0.002, "feedrate": 300.0, "dpi": 96.0, "origin": [0.0, 0.0] },
            "machine": {
                "supported_functionality": { "circular_interpolation": false },
                "tool_on_sequence": "M4 S1000",
                "tool_off_sequence": "M5",
                "begin_sequence": "G21 G90",
                "end_sequence": "M5"
            },
            "postprocess": { "checksums": false, "line_numbers": false, "newline_before_comment": false },
            "version": "V5"
        }),
        work_dir: dir.join("work"),
    };
    let out = preparer.prepare(&request).unwrap();
    let b = out.bounds.unwrap();
    // The bounds start at the origin, where the machine is assumed to begin.
    assert_eq!((b.min.x, b.min.y), (0.0, 0.0), "{b:?}");
    assert!(
        (b.max.x - 190.0).abs() < 0.01 && (b.max.y - 100.0).abs() < 0.01,
        "{b:?}"
    );
    // 540 mm of perimeter at 300 mm/min is 108 s, plus the rapid moves.
    assert!(
        out.estimates.duration_seconds >= 108.0,
        "{:?}",
        out.estimates
    );
    assert!(
        out.preparer.version.starts_with("0.0."),
        "{}",
        out.preparer.version
    );
}
