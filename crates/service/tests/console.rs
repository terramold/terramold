//! The local console: what the agent shows on this computer.

use std::sync::{Arc, Mutex};

use terramold_service::console::{Console, MachineSummary, Status};

fn status() -> Arc<Mutex<Status>> {
    Arc::new(Mutex::new(Status {
        machines: vec![MachineSummary {
            name: "cnc-3018".into(),
            firmware: "grbl".into(),
            connected: true,
            phase: "Idle".into(),
            message: None,
        }],
    }))
}

#[test]
fn the_status_is_served_as_json() {
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status()).unwrap();
    let url = format!("http://{}/api/status", console.address());
    let body = ureq::get(&url)
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["machines"][0]["name"], "cnc-3018");
    assert_eq!(json["machines"][0]["connected"], true);
}

#[test]
fn the_page_names_the_machines() {
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status()).unwrap();
    let url = format!("http://{}/", console.address());
    let mut response = ureq::get(&url).call().unwrap();
    let body = response.body_mut().read_to_string().unwrap();
    assert!(body.contains("cnc-3018"), "{body}");
    assert!(body.contains("Terramold"));
}

#[test]
fn the_console_only_listens_on_this_computer() {
    let err = Console::start("0.0.0.0:0".parse().unwrap(), status()).unwrap_err();
    assert!(err.to_string().contains("loopback"), "{err}");
}

#[test]
fn unknown_paths_are_not_found() {
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status()).unwrap();
    let url = format!("http://{}/nope", console.address());
    let err = ureq::get(&url).call().unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(404)), "{err}");
}
