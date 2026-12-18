//! The local console: what the agent shows on this computer.

use std::sync::{Arc, Mutex};

use std::sync::atomic::{AtomicUsize, Ordering};

use terramold_service::console::{Account, Console, MachineSummary, Status};

fn status() -> Arc<Mutex<Status>> {
    Arc::new(Mutex::new(Status {
        machines: vec![MachineSummary {
            name: "cnc-3018".into(),
            firmware: "grbl".into(),
            connected: true,
            phase: "Idle".into(),
            message: None,
        }],
        ..Status::default()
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

fn counting() -> (Arc<AtomicUsize>, Arc<dyn Fn() + Send + Sync>) {
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&asked);
    (
        asked,
        Arc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        }),
    )
}

#[test]
fn the_status_says_whether_this_computer_is_paired() {
    let shared = status();
    shared.lock().unwrap().account = Account::Pairing {
        code: "BCDF-GHJK".into(),
        url: "https://terramold.com/ligar?code=BCDF-GHJK".into(),
    };
    let console = Console::start("127.0.0.1:0".parse().unwrap(), shared).unwrap();
    let url = format!("http://{}/api/status", console.address());
    let body = ureq::get(&url)
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["account"]["state"], "pairing");
    assert_eq!(json["account"]["code"], "BCDF-GHJK");
}

#[test]
fn an_unpaired_computer_offers_to_pair_on_the_page() {
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status()).unwrap();
    let url = format!("http://{}/", console.address());
    let body = ureq::get(&url)
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(body.contains("Connect to your account"), "{body}");
}

#[test]
fn pairing_starts_when_this_computer_asks_for_it() {
    let (asked, pair) = counting();
    let console =
        Console::start_with("127.0.0.1:0".parse().unwrap(), status(), Some(pair)).unwrap();
    let url = format!("http://{}/api/pair", console.address());
    let response = ureq::post(&url)
        .header("X-Terramold", "1")
        .send_empty()
        .unwrap();
    assert_eq!(response.status(), 202);
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

#[test]
fn a_web_page_cannot_start_pairing() {
    let (asked, pair) = counting();
    let console =
        Console::start_with("127.0.0.1:0".parse().unwrap(), status(), Some(pair)).unwrap();
    let url = format!("http://{}/api/pair", console.address());
    // A plain form post from a page carries no custom header.
    let err = ureq::post(&url).send_empty().unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(403)), "{err}");
    // A page reached by another name, as in DNS rebinding, is refused too.
    let err = ureq::post(&url)
        .header("X-Terramold", "1")
        .header("Host", "evil.example")
        .send_empty()
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(403)), "{err}");
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}

#[test]
fn reading_the_status_is_refused_under_another_name() {
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status()).unwrap();
    let url = format!("http://{}/api/status", console.address());
    let err = ureq::get(&url)
        .header("Host", "evil.example")
        .call()
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(403)), "{err}");
}
