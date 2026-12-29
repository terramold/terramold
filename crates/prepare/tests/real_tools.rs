//! Preparers against real tools, when they are installed.
//!
//! These tests are ignored by default because CI does not install slicers or
//! CAM tools. Run them with `cargo test -p terramold-prepare -- --ignored`
//! after installing the tool, for example `cargo install svg2gcode-cli@0.0.17 --locked`
//! or `apt-get install prusa-slicer`.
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

/// A 20 mm cube as ASCII STL, two triangles per face.
fn cube_stl(size: f64) -> String {
    let s = size;
    let v = |x: f64, y: f64, z: f64| format!("vertex {x} {y} {z}");
    let faces: [[(f64, f64, f64); 4]; 6] = [
        [(0., 0., 0.), (0., s, 0.), (s, s, 0.), (s, 0., 0.)],
        [(0., 0., s), (s, 0., s), (s, s, s), (0., s, s)],
        [(0., 0., 0.), (s, 0., 0.), (s, 0., s), (0., 0., s)],
        [(0., s, 0.), (0., s, s), (s, s, s), (s, s, 0.)],
        [(0., 0., 0.), (0., 0., s), (0., s, s), (0., s, 0.)],
        [(s, 0., 0.), (s, s, 0.), (s, s, s), (s, 0., s)],
    ];
    let mut out = String::from("solid cube\n");
    for [a, b, c, d] in faces {
        for [p, q, r] in [[a, b, c], [a, c, d]] {
            out.push_str("facet normal 0 0 0\nouter loop\n");
            for (x, y, z) in [p, q, r] {
                out.push_str(&v(x, y, z));
                out.push('\n');
            }
            out.push_str("endloop\nendfacet\n");
        }
    }
    out.push_str("endsolid cube\n");
    out
}

#[test]
#[ignore = "needs prusa-slicer installed"]
fn prusaslicer_slices_a_cube_inside_the_printer() {
    let spec = catalog::built_in()
        .into_iter()
        .find(|s| s.preparer_type == "prusaslicer")
        .unwrap();
    let preparer = CommandPreparer::new(spec).expect("prusa-slicer on PATH");
    let dir = common::temp_dir("real-prusaslicer");
    let stl = cube_stl(20.0);
    let path = dir.join("cube.stl");
    std::fs::write(&path, &stl).unwrap();
    let request = Request {
        inputs: vec![DesignInput {
            name: "design".into(),
            path,
            digest: sha256(stl.as_bytes()),
            media_type: catalog::STL.into(),
        }],
        machine: MachineProfile {
            envelope: Envelope::from_size(250.0, 210.0, 220.0),
            max_nozzle_temperature: Some(300.0),
            max_bed_temperature: Some(110.0),
            ..MachineProfile::default()
        },
        material_preset: Some("pla".into()),
        settings: serde_json::json!({
            "bed_shape": "0x0,250x0,250x210,0x210",
            "nozzleDiameter": 0.4,
            "layerHeight": 0.2,
            "wallLoops": 2,
            "temperature": 210,
            "bed_temperature": 60,
            "fill_density": "15%",
        }),
        work_dir: dir.join("work"),
    };
    let out = preparer.prepare(&request).unwrap();
    let b = out.bounds.unwrap();
    // The cube is centred on the bed; the skirt adds a few millimetres.
    assert!(b.max.x - b.min.x >= 20.0 && b.max.x <= 250.0, "{b:?}");
    assert!((b.max.z - 20.0).abs() < 0.5, "{b:?}");
    assert!(out.estimates.duration_seconds > 60.0, "{:?}", out.estimates);
    assert!(
        out.preparer.version.starts_with("2."),
        "{}",
        out.preparer.version
    );
}
