//! The adapter's HTTP API in front of a simulated machine.

use serde_json::json;
use terramold_adapter::claim::Claim;
use terramold_adapter::{Adapter, AdapterInfo, MAX_INPUT_BYTES, Request};
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_model::digest;

const KEY: &str = "0123456789abcdef0123456789abcdef";
const GCODE: &[u8] = b"G28\nG1 X10\n";

fn adapter() -> Adapter<SimulatedMachine> {
    let info = AdapterInfo {
        serial: "tma-01-7f3c".into(),
        version: "0.1.0".into(),
        firmware: None,
    };
    Adapter::new(
        info,
        SimulatedMachine::new(SimConfig::default()),
        Claim::default(),
    )
}

fn request(method: &str, path: &str, key: Option<&str>, body: &[u8]) -> Request {
    let mut headers = Vec::new();
    if let Some(k) = key {
        headers.push(("authorization".to_owned(), format!("Bearer {k}")));
    }
    Request {
        method: method.into(),
        path: path.into(),
        headers,
        body: body.to_vec(),
    }
}

fn claimed() -> Adapter<SimulatedMachine> {
    let mut a = adapter();
    a.press_button(0.0);
    let body = json!({ "key": KEY }).to_string();
    assert_eq!(
        a.handle(
            &request("POST", "/v1/adapter/claim", None, body.as_bytes()),
            1.0
        )
        .status,
        204
    );
    a
}

fn stage(a: &mut Adapter<SimulatedMachine>, name: &str, bytes: &[u8], digest: &str) -> u16 {
    let mut r = request(
        "PUT",
        &format!("/v1/adapter/inputs/{name}"),
        Some(KEY),
        bytes,
    );
    r.headers.push(("x-terramold-digest".into(), digest.into()));
    a.handle(&r, 2.0).status
}

fn start(a: &mut Adapter<SimulatedMachine>, attempt: &str) -> serde_json::Value {
    let body = json!({ "attempt": attempt, "job": "bracket", "input": "toolpath" }).to_string();
    let r = a.handle(
        &request("POST", "/v1/adapter/attempts", Some(KEY), body.as_bytes()),
        3.0,
    );
    assert_eq!(r.status, 200);
    r.value()
}

#[test]
fn tells_anyone_what_it_is_but_works_only_for_its_agent() {
    let mut a = adapter();
    let about = a.handle(&request("GET", "/v1/adapter", None, b""), 0.0);
    assert_eq!(about.status, 200);
    let v = about.value();
    assert_eq!(v["adapter"]["claimed"], false);
    assert_eq!(
        v["driver"]["execution"], "Onboard",
        "the adapter keeps the whole input"
    );
    assert_eq!(v["driver"]["idempotentStart"], true);
    assert_eq!(
        a.handle(&request("GET", "/v1/adapter/observation", None, b""), 0.0)
            .status,
        401
    );
    assert_eq!(
        a.handle(
            &request("GET", "/v1/adapter/observation", Some(KEY), b""),
            0.0
        )
        .status,
        401
    );
}

#[test]
fn a_claim_needs_someone_to_press_the_button() {
    let mut a = adapter();
    let body = json!({ "key": KEY }).to_string();
    let r = a.handle(
        &request("POST", "/v1/adapter/claim", None, body.as_bytes()),
        0.0,
    );
    assert_eq!(r.status, 403);
    assert_eq!(r.value()["error"], "PressTheButton");
    let short = json!({ "key": "short" }).to_string();
    a.press_button(0.0);
    assert_eq!(
        a.handle(
            &request("POST", "/v1/adapter/claim", None, short.as_bytes()),
            1.0
        )
        .status,
        400
    );
    assert_eq!(
        a.handle(
            &request("POST", "/v1/adapter/claim", None, body.as_bytes()),
            1.0
        )
        .status,
        204
    );
    assert!(a.claim().is_claimed());
    assert_eq!(
        a.handle(
            &request("GET", "/v1/adapter/observation", Some(KEY), b""),
            2.0
        )
        .status,
        200
    );
}

#[test]
fn takes_only_an_input_that_matches_its_digest() {
    let mut a = claimed();
    assert_eq!(
        stage(&mut a, "toolpath", GCODE, &digest::sha256(b"other")),
        422
    );
    assert_eq!(
        stage(&mut a, "toolpath", GCODE, &digest::sha256(GCODE)),
        204
    );
    let big = vec![b'G'; MAX_INPUT_BYTES + 1];
    assert_eq!(stage(&mut a, "big", &big, &digest::sha256(&big)), 413);
}

#[test]
fn a_start_sent_again_never_reaches_the_machine_twice() {
    let mut a = claimed();
    stage(&mut a, "toolpath", GCODE, &digest::sha256(GCODE));
    assert_eq!(start(&mut a, "bracket-1")["outcome"], "Accepted");
    assert_eq!(start(&mut a, "bracket-1")["outcome"], "Accepted");
    assert_eq!(a.driver_mut().physical_starts(), 1);
    let o = a
        .handle(
            &request("GET", "/v1/adapter/observation", Some(KEY), b""),
            4.0,
        )
        .value();
    assert_eq!(o["phase"], "Busy");
    assert_eq!(o["attempt"]["id"], "bracket-1");
}

#[test]
fn pauses_resumes_and_cancels_the_attempt() {
    let mut a = claimed();
    stage(&mut a, "toolpath", GCODE, &digest::sha256(GCODE));
    start(&mut a, "bracket-1");
    for action in ["pause", "resume", "cancel"] {
        let path = format!("/v1/adapter/attempts/bracket-1/{action}");
        assert_eq!(
            a.handle(&request("POST", &path, Some(KEY), b"{}"), 5.0)
                .status,
            204,
            "{action}"
        );
    }
    let path = "/v1/adapter/attempts/bracket-1/jog";
    assert_eq!(
        a.handle(&request("POST", path, Some(KEY), b"{}"), 5.0)
            .status,
        404,
        "no motion over the API"
    );
}
