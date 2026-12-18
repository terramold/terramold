//! Splitting a Batch into Jobs over the machines of a site (ADR 0009).

use serde_json::{Value, json};
use terramold_batch::{
    Batch, BatchItem, BatchPhase, Candidate, OnFailure, Part, PlannedInput, Prepared, Recipe, plan,
};
use terramold_model::{Control, Input};

fn recipe(name: &str, process: &str, copies_per_run: u32, intent: Value) -> Recipe {
    Recipe {
        name: name.to_owned(),
        process: process.to_owned(),
        file: Input::new(
            "recipe",
            &format!("https://files.example.com/{name}.3mf"),
            "sha256:aa",
            "model/3mf",
        ),
        preparer: "orcaslicer".to_owned(),
        version: None,
        material_preset: Some("petg-generic".to_owned()),
        copies_per_run,
        run_seconds: Some(3600.0),
        intent: intent.as_object().cloned().unwrap_or_default(),
        machine_bound: vec!["nozzleDiameter".to_owned()],
        prepared: Vec::new(),
    }
}

fn part(name: &str, recipes: Vec<Recipe>) -> Part {
    Part {
        name: name.to_owned(),
        recipes,
    }
}

fn printer(name: &str, nozzle: f64) -> Candidate {
    Candidate::new(name, &["fdm"]).with_setting("nozzleDiameter", json!(nozzle))
}

fn bracket() -> Part {
    part(
        "bracket",
        vec![recipe("strong", "fdm", 2, json!({ "layerHeight": 0.2 }))],
    )
}

fn batch(items: Vec<BatchItem>) -> Batch {
    Batch::new("brackets", items)
}

#[test]
fn copies_are_spread_over_the_machines_that_are_free_soonest() {
    let mut b = batch(vec![BatchItem::new("bracket", 10)]);
    let machines = [printer("a", 0.4), printer("b", 0.4), printer("c", 0.4)];
    let jobs = plan(&mut b, &[bracket()], &machines);

    let placed: Vec<(&str, u32, f64)> = jobs
        .iter()
        .map(|j| (j.machine.as_str(), j.copies, j.start_after))
        .collect();
    assert_eq!(
        placed,
        [
            ("a", 2, 0.0),
            ("b", 2, 0.0),
            ("c", 2, 0.0),
            ("a", 2, 3600.0),
            ("b", 2, 3600.0)
        ]
    );
    assert_eq!(b.status.phase, BatchPhase::Running);
    assert_eq!(b.status.items[0].running, 10);
}

#[test]
fn a_machine_that_is_busy_gets_work_after_the_idle_ones() {
    let mut b = batch(vec![BatchItem::new("bracket", 4)]);
    let machines = [printer("busy", 0.4).free_in(5000.0), printer("idle", 0.4)];
    let jobs = plan(&mut b, &[bracket()], &machines);
    let order: Vec<&str> = jobs.iter().map(|j| j.machine.as_str()).collect();
    assert_eq!(order, ["idle", "idle"]);
}

#[test]
fn the_last_job_makes_only_the_copies_left() {
    let mut b = batch(vec![BatchItem::new("bracket", 5)]);
    let jobs = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    let copies: Vec<u32> = jobs.iter().map(|j| j.copies).collect();
    assert_eq!(copies, [2, 2, 1]);
}

#[test]
fn different_processes_run_at_the_same_time() {
    let figure = part(
        "figure",
        vec![recipe("resin", "resin", 4, json!({ "layerHeight": 0.05 }))],
    );
    let mut b = batch(vec![
        BatchItem::new("bracket", 2),
        BatchItem::new("figure", 4),
    ]);
    let vat = Candidate::new("vat", &["resin"]);
    let mut fig = figure;
    fig.recipes[0].machine_bound.clear();
    let jobs = plan(&mut b, &[bracket(), fig], &[printer("a", 0.4), vat]);
    let placed: Vec<(&str, &str, f64)> = jobs
        .iter()
        .map(|j| (j.part.as_str(), j.machine.as_str(), j.start_after))
        .collect();
    assert_eq!(placed, [("bracket", "a", 0.0), ("figure", "vat", 0.0)]);
}

#[test]
fn machine_bound_settings_take_the_machine_value_and_intent_is_kept() {
    let mut b = batch(vec![BatchItem::new("bracket", 2)]);
    let jobs = plan(&mut b, &[bracket()], &[printer("a", 0.6)]);
    match &jobs[0].input {
        PlannedInput::Prepare {
            preparer,
            settings,
            material_preset,
            ..
        } => {
            assert_eq!(preparer, "orcaslicer");
            assert_eq!(material_preset.as_deref(), Some("petg-generic"));
            assert_eq!(settings["layerHeight"], json!(0.2));
            assert_eq!(settings["nozzleDiameter"], json!(0.6));
        }
        other => panic!("expected a preparation, got {other:?}"),
    }
}

#[test]
fn a_machine_where_the_intent_cannot_hold_is_left_out_with_the_reason() {
    let thin = part(
        "bracket",
        vec![recipe("fine", "fdm", 1, json!({ "layerHeight": 0.12 }))],
    );
    let mut b = batch(vec![BatchItem::new("bracket", 1)]);
    let jobs = plan(&mut b, &[thin], &[printer("big-nozzle", 0.8)]);
    assert!(jobs.is_empty());
    assert_eq!(b.status.phase, BatchPhase::Failed);
    let message = b.status.message.as_deref().unwrap_or_default();
    assert!(message.contains("big-nozzle"), "{message}");
    assert!(message.contains("layerHeight"), "{message}");
}

#[test]
fn a_machine_that_does_not_report_a_machine_bound_setting_is_left_out() {
    let mut b = batch(vec![BatchItem::new("bracket", 1)]);
    let jobs = plan(&mut b, &[bracket()], &[Candidate::new("unknown", &["fdm"])]);
    assert!(jobs.is_empty());
    let message = b.status.message.as_deref().unwrap_or_default();
    assert!(message.contains("nozzleDiameter"), "{message}");
}

#[test]
fn a_prepared_input_is_used_on_the_machines_it_was_made_for() {
    let mut strong = recipe("strong", "fdm", 2, json!({ "layerHeight": 0.2 }));
    strong.prepared.push(Prepared {
        machine: None,
        labels: [("model".to_owned(), "prusa-mk4".to_owned())].into(),
        input: Input::new(
            "toolpath",
            "https://f.example.com/mk4.gcode",
            "sha256:bb",
            "text/x-gcode",
        ),
    });
    let mut b = batch(vec![BatchItem::new("bracket", 4)]);
    let machines = [
        printer("mk4", 0.4).with_label("model", "prusa-mk4"),
        printer("voron", 0.4),
    ];
    let jobs = plan(&mut b, &[part("bracket", vec![strong])], &machines);
    assert!(matches!(&jobs[0].input, PlannedInput::Prepared(i) if i.uri.ends_with("mk4.gcode")));
    assert!(matches!(&jobs[1].input, PlannedInput::Prepare { .. }));
}

#[test]
fn the_machine_selector_restricts_the_machines() {
    let mut b = batch(vec![BatchItem::new("bracket", 2)]);
    b.machine_selector
        .insert("room".to_owned(), "lab".to_owned());
    let machines = [
        printer("a", 0.4),
        printer("b", 0.4).with_label("room", "lab"),
    ];
    let jobs = plan(&mut b, &[bracket()], &machines);
    assert_eq!(jobs[0].machine, "b");
}

#[test]
fn recipes_are_tried_in_the_order_the_batch_prefers() {
    let p = part(
        "bracket",
        vec![
            recipe("strong", "fdm", 2, json!({ "layerHeight": 0.2 })),
            recipe("draft", "fdm", 4, json!({ "layerHeight": 0.28 })),
        ],
    );
    let mut item = BatchItem::new("bracket", 4);
    item.recipes = vec!["draft".to_owned(), "strong".to_owned()];
    let mut b = batch(vec![item]);
    let jobs = plan(&mut b, &[p], &[printer("a", 0.4)]);
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].recipe, "draft");
}

#[test]
fn failed_copies_get_a_new_job_when_the_batch_replaces_them() {
    let mut b = batch(vec![BatchItem::new("bracket", 4)]);
    let machines = [printer("a", 0.4)];
    let first = plan(&mut b, &[bracket()], &machines);
    b.record(&first[0].name, false);
    b.record(&first[1].name, true);
    assert_eq!(b.status.items[0].failed, 2);
    assert_eq!(b.status.items[0].made, 2);

    let again = plan(&mut b, &[bracket()], &machines);
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].copies, 2);
    assert_ne!(again[0].name, first[0].name);
    assert_eq!(b.status.jobs.len(), 3);

    b.record(&again[0].name, true);
    plan(&mut b, &[bracket()], &machines);
    assert_eq!(b.status.phase, BatchPhase::Succeeded);
}

#[test]
fn failed_copies_end_the_batch_when_it_stops_on_failure() {
    let mut b = batch(vec![BatchItem::new("bracket", 2)]);
    b.on_failure = OnFailure::Stop;
    let jobs = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    b.record(&jobs[0].name, false);
    let again = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    assert!(again.is_empty());
    assert_eq!(b.status.phase, BatchPhase::Failed);
}

#[test]
fn a_paused_or_cancelled_batch_creates_no_jobs() {
    let mut b = batch(vec![BatchItem::new("bracket", 2)]);
    b.control = Control::Pause;
    assert!(plan(&mut b, &[bracket()], &[printer("a", 0.4)]).is_empty());
    assert_eq!(b.status.phase, BatchPhase::Paused);
    b.control = Control::Cancel;
    assert!(plan(&mut b, &[bracket()], &[printer("a", 0.4)]).is_empty());
    assert_eq!(b.status.phase, BatchPhase::Cancelled);
}

#[test]
fn a_planned_job_becomes_a_pending_job_of_the_right_process() {
    let mut b = batch(vec![BatchItem::new("bracket", 2)]);
    let jobs = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    let job = jobs[0].to_job();
    assert_eq!(job.name, "brackets-1");
    assert_eq!(job.process, "fdm");
    assert_eq!(job.input.media_type, "model/3mf");
}

#[test]
fn a_withdrawn_job_gives_its_copies_back_without_failing_them() {
    let mut b = batch(vec![BatchItem::new("bracket", 4)]);
    let jobs = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    assert_eq!(jobs.len(), 2);

    b.withdraw(&jobs[1].name);
    assert_eq!(b.status.items[0].running, 2);
    assert_eq!(b.status.items[0].failed, 0);

    let again = plan(&mut b, &[bracket()], &[printer("a", 0.4)]);
    let names: Vec<&str> = again.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["brackets-3"], "names are never reused");
    assert_eq!(b.status.items[0].running, 4);
}
