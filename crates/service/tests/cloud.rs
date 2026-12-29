//! Talking to terramold.com as a paired site: report the machines, fetch
//! work, and say how each Batch goes.

use std::cell::RefCell;
use std::collections::VecDeque;

use serde_json::{Value, json};
use terramold_service::cloud::{Cloud, Http, MachineReport, Report, TaskReport};
use terramold_service::pair::{Credential, Form};
use terramold_service::remote::{Outcome, RemoteCommand, RemoteKind};

type Sent = (String, String, String, Option<Value>);

#[derive(Default)]
struct Api {
    answers: RefCell<VecDeque<(u16, String)>>,
    sent: RefCell<Vec<Sent>>,
}

impl Api {
    fn answer(self, status: u16, body: &str) -> Self {
        self.answers.borrow_mut().push_back((status, body.into()));
        self
    }
}

impl Http for Api {
    fn send(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), String> {
        self.sent
            .borrow_mut()
            .push((method.into(), url.into(), bearer.into(), body.cloned()));
        self.answers
            .borrow_mut()
            .pop_front()
            .ok_or_else(|| "no answer".into())
    }
}

/// The token endpoint: always gives new tokens.
struct Tokens;

impl Form for Tokens {
    fn post(&self, _: &str, fields: &[(&str, &str)]) -> Result<(u16, String), String> {
        assert!(fields.contains(&("refresh_token", "tmt_old")));
        Ok((
            200,
            r#"{"access_token":"tms_new","refresh_token":"tmt_new","token_type":"Bearer","expires_in":3600,"site_id":"s1"}"#
                .into(),
        ))
    }
}

fn credential() -> Credential {
    Credential {
        site_id: "s1".into(),
        access: "tms_old".into(),
        refresh: "tmt_old".into(),
    }
}

fn path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir()
        .join(format!("terramold-cloud-{name}-{}", std::process::id()))
        .join("credential.json")
}

#[test]
fn the_report_replaces_the_last_one() {
    let api = Api::default().answer(204, "");
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("report"),
    );
    let report = Report {
        machines: vec![MachineReport {
            key: "cnc-3018".into(),
            name: "cnc-3018".into(),
            process: "cnc".into(),
            driver: "grbl".into(),
            model: None,
            volume_mm: None,
            state: "idle".into(),
            materials: vec![],
            job: None,
        }],
        tasks: vec![TaskReport {
            key: "t1".into(),
            machine_key: "cnc-3018".into(),
            text: "Clear the bed".into(),
        }],
    };
    cloud.report(&report).unwrap();
    let sent = api.sent.borrow();
    assert_eq!(sent[0].0, "PUT");
    assert_eq!(
        sent[0].1,
        "https://api.terramold.com/v1/terramold/site/report"
    );
    assert_eq!(sent[0].2, "tms_old");
    let body = sent[0].3.as_ref().unwrap();
    assert_eq!(body["machines"][0]["state"], "idle");
    assert_eq!(body["machines"][0]["driver"], "grbl");
    assert_eq!(body["tasks"][0]["machine_key"], "cnc-3018");
}

#[test]
fn work_arrives_as_documents() {
    let work = json!({
        "batches": [{
            "apiVersion": "terramold.com/v1alpha1", "kind": "Batch",
            "metadata": { "name": "tm-0123456789ab" },
            "spec": { "items": [{ "partRef": { "name": "bracket" }, "quantity": 3 }] }
        }],
        "parts": [{
            "apiVersion": "terramold.com/v1alpha1", "kind": "Part",
            "metadata": { "name": "bracket" },
            "spec": { "recipes": [{ "name": "laser", "process": "laser", "preparer": "gcode",
                "file": { "uri": "https://f.example/b.gcode", "mediaType": "text/x-gcode",
                    "digest": "sha256:8b2c3d4e5f60718293a4b5c6d7e8f9a08b2c3d4e5f60718293a4b5c6d7e8f9a0" } }] }
        }],
        "cancel": ["tm-dead"],
        "done_tasks": ["t1"]
    });
    let api = Api::default().answer(200, &work.to_string());
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("work"),
    );
    let got = cloud.work().unwrap();
    assert_eq!(got.batches[0].name, "tm-0123456789ab");
    assert_eq!(got.parts[0].recipes[0].preparer, "gcode");
    assert_eq!(got.cancel, vec!["tm-dead".to_string()]);
    assert_eq!(got.done_tasks, vec!["t1".to_string()]);
    assert!(got.refused.is_empty());
}

#[test]
fn a_document_the_agent_cannot_read_is_set_aside_not_fatal() {
    let work = json!({
        "batches": [{ "apiVersion": "terramold.com/v1alpha1", "kind": "Batch",
            "metadata": { "name": "tm-bad" }, "spec": {} }],
        "parts": [], "cancel": [], "done_tasks": []
    });
    let api = Api::default().answer(200, &work.to_string());
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("bad"),
    );
    let got = cloud.work().unwrap();
    assert!(got.batches.is_empty());
    assert_eq!(got.refused.len(), 1);
}

#[test]
fn an_expired_token_is_refreshed_and_kept() {
    let file = path("refresh");
    let api = Api::default()
        .answer(401, r#"{"error":"invalid_token"}"#)
        .answer(
            200,
            r#"{"batches":[],"parts":[],"cancel":[],"done_tasks":[]}"#,
        );
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        file.clone(),
    );
    cloud.work().unwrap();
    assert_eq!(api.sent.borrow()[1].2, "tms_new");
    let saved = terramold_service::pair::load(&file).unwrap().unwrap();
    assert_eq!(saved.refresh, "tmt_new");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
fn a_batch_status_goes_to_its_batch() {
    let api = Api::default().answer(204, "");
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("status"),
    );
    cloud
        .update_batch(
            "tm-0123456789ab",
            &json!({ "phase": "Running", "items": [], "jobs": [] }),
        )
        .unwrap();
    let sent = api.sent.borrow();
    assert_eq!(sent[0].0, "POST");
    assert_eq!(
        sent[0].1,
        "https://api.terramold.com/v1/terramold/site/batches/tm-0123456789ab"
    );
}

#[test]
fn a_batch_that_already_ended_on_the_site_takes_no_more_status() {
    let api = Api::default().answer(409, r#"{"error":"batch_ended"}"#);
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("ended"),
    );
    let status = json!({ "phase": "Cancelled", "items": [], "jobs": [] });
    assert!(
        cloud.update_batch("tm-0123456789ab", &status).is_ok(),
        "the site keeps its final state, so the agent stops sending"
    );
}

#[test]
fn progress_and_sizes_go_as_whole_numbers() {
    use terramold_service::cloud::{JobReport, Volume};
    let machine = MachineReport {
        key: "p1s".into(),
        name: "p1s".into(),
        process: "fdm".into(),
        driver: "bambu-lan".into(),
        model: None,
        volume_mm: Some(Volume {
            x: 256.0,
            y: 256.0,
            z: 255.6,
        }),
        state: "busy".into(),
        materials: Vec::new(),
        job: Some(JobReport {
            name: None,
            title: "bracket".into(),
            progress: 30.000_000_000_000_004,
            ends_at: None,
            pause: None,
        }),
    };
    let sent = serde_json::to_value(&machine).unwrap();
    assert_eq!(sent["job"]["progress"], json!(30));
    assert_eq!(sent["volume_mm"], json!({ "x": 256, "y": 256, "z": 256 }));
}

#[test]
fn commands_arrive_from_a_long_poll() {
    let api = Api::default().answer(
        200,
        r#"{"commands":[{"id":"c1","kind":"pause","machine":"p1s","job":"tm-0123456789ab-1",
            "created_at":"2026-12-29T12:00:00Z","expires_at":"2026-12-29T12:01:00Z"},
            {"id":"c2","kind":"cancel","machine":"cnc","job":null}],"work":true,"watched":true}"#,
    );
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("commands"),
    );
    let poll = cloud.commands(25).unwrap().expect("the relay is served");
    assert!(poll.work && poll.watched);
    assert_eq!(
        poll.commands,
        vec![
            RemoteCommand {
                id: "c1".into(),
                kind: RemoteKind::Pause,
                machine: "p1s".into(),
                job: Some("tm-0123456789ab-1".into()),
            },
            RemoteCommand {
                id: "c2".into(),
                kind: RemoteKind::Cancel,
                machine: "cnc".into(),
                job: None,
            },
        ]
    );
    let sent = api.sent.borrow();
    assert_eq!(sent[0].0, "GET");
    assert_eq!(
        sent[0].1,
        "https://api.terramold.com/v1/terramold/site/commands?wait=25"
    );
}

#[test]
fn a_site_without_the_relay_answers_none() {
    let api = Api::default().answer(404, r#"{"error":"not_found"}"#);
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("no-relay"),
    );
    assert_eq!(cloud.commands(25).unwrap(), None);
}

#[test]
fn a_command_we_do_not_know_is_skipped() {
    let api = Api::default().answer(
        200,
        r#"{"commands":[{"id":"c1","kind":"home","machine":"cnc"},{"id":"c2","kind":"resume","machine":"cnc"}],"work":false,"watched":false}"#,
    );
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("unknown-command"),
    );
    let poll = cloud.commands(0).unwrap().unwrap();
    assert_eq!(poll.commands.len(), 1);
    assert_eq!(poll.commands[0].id, "c2");
    assert_eq!(poll.unknown, vec!["c1".to_owned()]);
}

#[test]
fn the_answer_to_a_command_says_what_was_done() {
    let api = Api::default().answer(204, "").answer(409, "{}");
    let mut cloud = Cloud::new(
        &api,
        &Tokens,
        "https://api.terramold.com",
        credential(),
        path("answer"),
    );
    cloud
        .answer("c1", &Outcome::Refused("Someone must look at it.".into()))
        .unwrap();
    // A command already answered keeps its answer.
    cloud.answer("c1", &Outcome::Done).unwrap();
    let sent = api.sent.borrow();
    assert_eq!(sent[0].0, "POST");
    assert_eq!(
        sent[0].1,
        "https://api.terramold.com/v1/terramold/site/commands/c1"
    );
    assert_eq!(
        sent[0].3.as_ref().unwrap(),
        &json!({ "state": "refused", "message": "Someone must look at it." })
    );
}
