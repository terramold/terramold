//! Finding Terramold adapter boards and adding them from the workshop window.

use std::sync::{Arc, Mutex};

use serde_json::json;
use terramold_service::adapters::{self, ClaimError, Found};
use terramold_service::config::{Connection, Dialect, SiteConfig};
use terramold_service::console::{Actions, Console, Status};

fn about(claimed: bool, family: Option<&str>) -> Vec<u8> {
    let firmware = family.map(|f| json!({ "family": f, "name": "Grbl 1.1h" }));
    serde_json::to_vec(&json!({
        "adapter": { "serial": "tma-01-7f3c", "version": "0.1.0", "claimed": claimed, "firmware": firmware },
        "driver": {}
    }))
    .unwrap()
}

#[test]
fn a_board_says_what_it_is_and_what_it_drives() {
    let found =
        adapters::describe("terramold-7f3c.local", 80, &about(false, Some("Grbl"))).unwrap();
    assert_eq!(
        found,
        Found {
            serial: "tma-01-7f3c".into(),
            host: "terramold-7f3c.local".into(),
            port: 80,
            claimed: false,
            dialect: Some(Dialect::Grbl),
            firmware: Some("Grbl 1.1h".into()),
        }
    );
    let waiting = adapters::describe("10.0.0.9", 8080, &about(true, None)).unwrap();
    assert_eq!(waiting.dialect, None);
    assert!(waiting.claimed);
    assert!(adapters::describe("10.0.0.9", 80, b"<html>").is_none());
}

#[test]
fn a_claimed_board_becomes_a_machine_of_the_site() {
    let found =
        adapters::describe("terramold-7f3c.local", 80, &about(false, Some("Marlin"))).unwrap();
    let mut site = SiteConfig::default();
    let key = adapters::new_key();
    let name = adapters::add(&mut site, &found, &key).unwrap();
    assert_eq!(name, "tma-01-7f3c");
    let machine = &site.machines[0];
    assert_eq!(machine.dialect, Dialect::Marlin);
    assert_eq!(
        machine.connection,
        Connection::Adapter {
            host: "terramold-7f3c.local".into(),
            port: 80,
            key: key.clone()
        }
    );
    // Claiming it again keeps one machine and takes the new key.
    let again = adapters::new_key();
    assert_eq!(
        adapters::add(&mut site, &found, &again).unwrap(),
        "tma-01-7f3c"
    );
    assert_eq!(site.machines.len(), 1);
    assert!(
        matches!(&site.machines[0].connection, Connection::Adapter { key, .. } if *key == again)
    );
}

#[test]
fn a_board_that_has_not_recognised_its_machine_cannot_be_added() {
    let found = adapters::describe("10.0.0.9", 80, &about(false, None)).unwrap();
    let err = adapters::add(&mut SiteConfig::default(), &found, &adapters::new_key()).unwrap_err();
    assert!(err.contains("machine"), "{err}");
}

#[test]
fn every_key_is_long_and_new() {
    let (a, b) = (adapters::new_key(), adapters::new_key());
    assert!(a.len() >= 32 && b.len() >= 32);
    assert_ne!(a, b);
    assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));
}

fn board() -> Found {
    Found {
        serial: "tma-01-7f3c".into(),
        host: "terramold-7f3c.local".into(),
        port: 80,
        claimed: false,
        dialect: Some(Dialect::Grbl),
        firmware: Some("Grbl 1.1h".into()),
    }
}

type Asked = Arc<Mutex<Vec<(String, u16)>>>;

fn console(answer: Result<String, ClaimError>) -> (Console, Asked) {
    let asked: Asked = Arc::default();
    let into = Arc::clone(&asked);
    let answer = Arc::new(answer);
    let actions = Actions {
        find_adapters: Some(Arc::new(|| vec![board()])),
        claim_adapter: Some(Arc::new(move |host: &str, port: u16| {
            into.lock().unwrap().push((host.to_string(), port));
            (*answer).clone()
        })),
        ..Actions::default()
    };
    let status = Arc::new(Mutex::new(Status::default()));
    (
        Console::start_full("127.0.0.1:0".parse().unwrap(), status, actions).unwrap(),
        asked,
    )
}

#[test]
fn the_window_lists_the_boards_on_the_network() {
    let (console, _) = console(Ok("tma-01-7f3c".into()));
    let body = ureq::get(&format!("http://{}/api/adapters", console.address()))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    let list: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(list[0]["serial"], "tma-01-7f3c");
    assert_eq!(list[0]["dialect"], "grbl");
}

#[test]
fn the_window_claims_a_board_after_its_button_is_pressed() {
    let (console, asked) = console(Ok("tma-01-7f3c".into()));
    let url = format!("http://{}/api/adapters/claim", console.address());
    let body = r#"{"host":"terramold-7f3c.local","port":80}"#;
    let err = ureq::post(&url).send(body).unwrap_err();
    assert!(
        matches!(err, ureq::Error::StatusCode(403)),
        "a page cannot claim: {err}"
    );
    assert!(asked.lock().unwrap().is_empty());
    let mut response = ureq::post(&url)
        .header("X-Terramold", "1")
        .send(body)
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(
        response
            .body_mut()
            .read_to_string()
            .unwrap()
            .contains("tma-01-7f3c")
    );
    assert_eq!(
        asked.lock().unwrap()[0],
        ("terramold-7f3c.local".to_string(), 80)
    );
}

#[test]
fn the_window_asks_for_the_button_when_nobody_pressed_it() {
    let (console, _) = console(Err(ClaimError::PressTheButton));
    let err = ureq::post(&format!("http://{}/api/adapters/claim", console.address()))
        .header("X-Terramold", "1")
        .send(r#"{"host":"terramold-7f3c.local","port":80}"#)
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(409)), "{err}");
}
