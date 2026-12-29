//! Parts and Batches arrive as specification documents.

use serde_json::json;
use terramold_batch::documents::{batch_from_document, part_from_document, status_document};
use terramold_batch::{BatchPhase, OnFailure};
use terramold_model::Control;

fn part_doc() -> serde_json::Value {
    json!({
        "apiVersion": "terramold.com/v1alpha1",
        "kind": "Part",
        "metadata": { "name": "shelf-bracket" },
        "spec": {
            "designs": [{ "name": "mesh", "uri": "https://f.example/b.stl",
                "digest": "sha256:7a1b2c3d4e5f60718293a4b5c6d7e8f97a1b2c3d4e5f60718293a4b5c6d7e8f9",
                "mediaType": "model/stl" }],
            "recipes": [{
                "name": "fdm-petg-strong",
                "process": "fdm",
                "file": { "uri": "https://f.example/b.3mf",
                    "digest": "sha256:8b2c3d4e5f60718293a4b5c6d7e8f9a08b2c3d4e5f60718293a4b5c6d7e8f9a0",
                    "mediaType": "model/3mf" },
                "preparer": "orcaslicer",
                "version": ">=2.3.0",
                "materialPreset": "petg-generic",
                "copiesPerRun": 2,
                "intent": { "layerHeight": 0.2 },
                "machineBound": ["nozzleDiameter"],
                "prepared": [{
                    "compatibleWith": { "machineSelector": { "matchLabels": { "model": "prusa-mk4" } } },
                    "uri": "https://f.example/b-mk4.gcode",
                    "digest": "sha256:9c3d4e5f60718293a4b5c6d7e8f9a0b19c3d4e5f60718293a4b5c6d7e8f9a0b1",
                    "mediaType": "text/x-gcode"
                }, {
                    "compatibleWith": { "machineRef": { "name": "laser-1" } },
                    "uri": "https://f.example/b-laser.gcode",
                    "digest": "sha256:9c3d4e5f60718293a4b5c6d7e8f9a0b19c3d4e5f60718293a4b5c6d7e8f9a0b1",
                    "mediaType": "text/x-gcode"
                }]
            }, {
                "name": "minimal",
                "process": "laser",
                "file": { "uri": "https://f.example/b.svg",
                    "digest": "sha256:8b2c3d4e5f60718293a4b5c6d7e8f9a08b2c3d4e5f60718293a4b5c6d7e8f9a0",
                    "mediaType": "image/svg+xml" },
                "preparer": "svg2gcode"
            }]
        }
    })
}

#[test]
fn a_part_document_becomes_a_part() {
    let part = part_from_document(&part_doc()).unwrap();
    assert_eq!(part.name, "shelf-bracket");
    let strong = &part.recipes[0];
    assert_eq!(strong.file.name, "fdm-petg-strong");
    assert_eq!(strong.file.media_type, "model/3mf");
    assert_eq!(strong.version.as_deref(), Some(">=2.3.0"));
    assert_eq!(strong.copies_per_run, 2);
    assert_eq!(strong.intent["layerHeight"], json!(0.2));
    assert_eq!(strong.prepared[0].labels["model"], "prusa-mk4");
    assert_eq!(strong.prepared[0].machine, None);
    assert_eq!(strong.prepared[1].machine.as_deref(), Some("laser-1"));

    let minimal = &part.recipes[1];
    assert_eq!(minimal.copies_per_run, 1, "the default");
    assert!(minimal.intent.is_empty() && minimal.prepared.is_empty());
}

#[test]
fn a_document_of_another_kind_or_version_is_refused() {
    let mut doc = part_doc();
    doc["kind"] = json!("Batch");
    assert!(part_from_document(&doc).unwrap_err().contains("Part"));
    let mut doc = part_doc();
    doc["apiVersion"] = json!("terramold.com/v2");
    assert!(part_from_document(&doc).unwrap_err().contains("apiVersion"));
    let mut doc = part_doc();
    doc["spec"]["recipes"][0]["file"]["digest"] = json!("md5:abc");
    assert!(part_from_document(&doc).unwrap_err().contains("digest"));
}

fn batch_doc() -> serde_json::Value {
    json!({
        "apiVersion": "terramold.com/v1alpha1",
        "kind": "Batch",
        "metadata": { "name": "tm-0123456789ab" },
        "spec": {
            "items": [{ "partRef": { "name": "shelf-bracket" }, "quantity": 10,
                        "recipes": ["fdm-petg-strong"] }],
            "machineSelector": { "matchLabels": { "process": "fdm" } },
            "deadline": "2026-12-20T18:00:00Z",
            "control": "Pause"
        }
    })
}

#[test]
fn a_batch_document_becomes_a_batch_with_fresh_status() {
    let batch = batch_from_document(&batch_doc()).unwrap();
    assert_eq!(batch.name, "tm-0123456789ab");
    assert_eq!(batch.items[0].part, "shelf-bracket");
    assert_eq!(batch.items[0].quantity, 10);
    assert_eq!(batch.items[0].recipes, vec!["fdm-petg-strong".to_string()]);
    assert_eq!(batch.machine_selector["process"], "fdm");
    assert_eq!(batch.on_failure, OnFailure::Replace);
    assert_eq!(batch.control, Control::Pause);
    assert_eq!(batch.status.phase, BatchPhase::Pending);
    assert_eq!(batch.status.items[0].requested, 10);
}

#[test]
fn a_status_goes_back_in_the_specification_shape() {
    let mut batch = batch_from_document(&batch_doc()).unwrap();
    batch.status.phase = BatchPhase::Running;
    batch.status.items[0].running = 2;
    let doc = status_document(&batch.status, None);
    assert_eq!(doc["phase"], "Running");
    assert_eq!(doc["items"][0]["partRef"]["name"], "shelf-bracket");
    assert_eq!(doc["items"][0]["running"], 2);
    assert_eq!(doc["jobs"], json!([]));
    assert!(doc.get("completionTime").is_none());
}

#[test]
fn a_finished_status_says_when() {
    let mut batch = batch_from_document(&batch_doc()).unwrap();
    batch.status.phase = BatchPhase::Succeeded;
    let doc = status_document(&batch.status, Some(1_766_088_000));
    assert_eq!(doc["completionTime"], "2025-12-18T20:00:00Z");
}

#[test]
fn a_withdrawn_job_is_not_listed() {
    use terramold_batch::{BatchItem, Candidate, Part, Recipe, plan};
    use terramold_model::Input;
    let recipe = Recipe {
        name: "plain".to_owned(),
        process: "fdm".to_owned(),
        file: Input::new(
            "plain",
            "https://files.example.com/a.3mf",
            "sha256:aa",
            "model/3mf",
        ),
        preparer: "orcaslicer".to_owned(),
        version: None,
        material_preset: None,
        copies_per_run: 1,
        run_seconds: None,
        intent: serde_json::Map::new(),
        machine_bound: Vec::new(),
        prepared: Vec::new(),
    };
    let part = Part {
        name: "knob".to_owned(),
        recipes: vec![recipe],
    };
    let mut b = terramold_batch::Batch::new("knobs", vec![BatchItem::new("knob", 2)]);
    let jobs = plan(&mut b, &[part], &[Candidate::new("a", &["fdm"])]);
    b.withdraw(&jobs[0].name);

    let doc = status_document(&b.status, None);
    assert_eq!(doc["jobs"], json!([{ "name": "knobs-2" }]));
}

/// What terramold.com sends for "make 3 in PETG" from a project file.
#[test]
fn the_site_s_part_and_batch_are_read() {
    let part = json!({
        "apiVersion": "terramold.com/v1alpha1",
        "kind": "Part",
        "metadata": { "name": "tm-0123456789ab" },
        "spec": {
            "designs": [{
                "name": "model",
                "uri": "https://files.terramold.com/a/b/bracket.stl",
                "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "mediaType": "model/stl",
                "sizeBytes": 2048
            }],
            "recipes": [{
                "name": "fdm-petg",
                "process": "fdm",
                "file": {
                    "uri": "https://files.terramold.com/a/b/bracket.stl",
                    "digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                    "mediaType": "model/stl",
                    "sizeBytes": 2048
                },
                "preparer": "orcaslicer",
                "materialPreset": "petg"
            }]
        }
    });
    let batch = json!({
        "apiVersion": "terramold.com/v1alpha1",
        "kind": "Batch",
        "metadata": {
            "name": "tm-0123456789ab",
            "annotations": { "terramold.com/title": "bracket.stl", "terramold.com/material": "petg" }
        },
        "spec": {
            "items": [{ "partRef": { "name": "tm-0123456789ab" }, "quantity": 3, "recipes": ["fdm-petg"] }],
            "onFailure": "Replace",
            "control": "Run"
        }
    });
    let part = part_from_document(&part).unwrap();
    assert_eq!(part.recipes[0].material_preset.as_deref(), Some("petg"));
    assert_eq!(part.recipes[0].copies_per_run, 1);
    let batch = batch_from_document(&batch).unwrap();
    assert_eq!(batch.items[0].quantity, 3);
    assert_eq!(batch.items[0].recipes, ["fdm-petg"]);
}
