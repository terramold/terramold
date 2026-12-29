//! Turning remote control on and off from this computer.

use std::sync::{Arc, Mutex};

use terramold_service::config::{self, SiteConfig};
use terramold_service::console::{Account, Console, RemoteControl, Status};

type Seen = Arc<Mutex<Vec<bool>>>;

fn recording() -> (Seen, RemoteControl) {
    let seen: Seen = Arc::default();
    let into = Arc::clone(&seen);
    let set: RemoteControl = Arc::new(move |allowed| {
        into.lock().unwrap().push(allowed);
        Ok(())
    });
    (seen, set)
}

fn console(set: Option<RemoteControl>) -> Console {
    let status = Arc::new(Mutex::new(Status::default()));
    Console::start_with_actions("127.0.0.1:0".parse().unwrap(), status, None, set).unwrap()
}

fn url(console: &Console) -> String {
    format!("http://{}/api/remote-control", console.address())
}

#[test]
fn this_computer_turns_remote_control_off_and_on() {
    let (seen, set) = recording();
    let console = console(Some(set));
    for (body, allowed) in [
        (r#"{"allowed":false}"#, false),
        (r#"{"allowed":true}"#, true),
    ] {
        let response = ureq::post(&url(&console))
            .header("X-Terramold", "1")
            .header("Content-Type", "application/json")
            .send(body)
            .unwrap();
        assert_eq!(response.status(), 204);
        assert_eq!(seen.lock().unwrap().last(), Some(&allowed));
    }
}

#[test]
fn a_web_page_cannot_change_remote_control() {
    let (seen, set) = recording();
    let console = console(Some(set));
    let err = ureq::post(&url(&console))
        .send(r#"{"allowed":true}"#)
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(403)), "{err}");
    let err = ureq::post(&url(&console))
        .header("X-Terramold", "1")
        .header("Host", "evil.example")
        .send(r#"{"allowed":true}"#)
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(403)), "{err}");
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_request_without_a_choice_is_refused() {
    let (seen, set) = recording();
    let console = console(Some(set));
    let err = ureq::post(&url(&console))
        .header("X-Terramold", "1")
        .send("on")
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(400)), "{err}");
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_console_that_cannot_change_it_says_so() {
    let err = ureq::post(&url(&console(None)))
        .header("X-Terramold", "1")
        .send(r#"{"allowed":true}"#)
        .unwrap_err();
    assert!(matches!(err, ureq::Error::StatusCode(501)), "{err}");
}

#[test]
fn the_choice_is_kept_in_the_site_file_and_on_stays_the_default() {
    let dir = std::env::temp_dir().join(format!("terramold-remote-{}", std::process::id()));
    let path = dir.join("site.json");
    config::save(&path, &SiteConfig::default()).unwrap();

    config::set_remote_control(&path, false).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(r#""remoteControl": false"#), "{text}");
    assert!(!config::load(&path).unwrap().remote_control_allowed());

    config::set_remote_control(&path, true).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("remoteControl"), "on is the default: {text}");
    assert!(config::load(&path).unwrap().remote_control_allowed());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_page_offers_the_switch() {
    let status = Arc::new(Mutex::new(Status {
        account: Account::Paired,
        remote_control: true,
        ..Status::default()
    }));
    let console = Console::start("127.0.0.1:0".parse().unwrap(), status).unwrap();
    let html = ureq::get(&format!("http://{}/", console.address()))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(
        html.contains(r#"id="remote-control""#),
        "the switch is drawn"
    );
    assert!(
        html.contains("/api/remote-control"),
        "and it posts the choice"
    );
}
