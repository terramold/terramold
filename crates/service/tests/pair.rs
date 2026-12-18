//! Pairing this computer with a person's Terramold account by a short code.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::time::Duration;

use terramold_service::pair::{Credential, Form, Pairing, Poll, load, pair, refresh, save, start};

/// A post: where it went and its fields.
type Post = (String, Vec<(String, String)>);

/// Answers posts from a script and records them.
#[derive(Default)]
struct Script {
    answers: RefCell<VecDeque<(u16, String)>>,
    posts: RefCell<Vec<Post>>,
}

impl Script {
    fn answer(self, status: u16, body: &str) -> Self {
        self.answers.borrow_mut().push_back((status, body.into()));
        self
    }
}

impl Form for Script {
    fn post(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, String), String> {
        self.posts.borrow_mut().push((
            url.into(),
            fields
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
        ));
        self.answers
            .borrow_mut()
            .pop_front()
            .ok_or_else(|| "no answer".to_string())
    }
}

const STARTED: &str = r#"{"device_code":"tmd_x","user_code":"BCDF-GHJK",
  "verification_uri":"https://terramold.com/ligar",
  "verification_uri_complete":"https://terramold.com/ligar?code=BCDF-GHJK",
  "expires_in":900,"interval":5}"#;
const TOKENS: &str = r#"{"access_token":"tms_a","refresh_token":"tmt_r","token_type":"Bearer",
  "expires_in":3600,"site_id":"0193f2a0-5b7e-7c3d-9a41-6f2e8d1c4b60"}"#;

fn oauth(error: &str) -> String {
    format!(r#"{{"error":"{error}","error_description":"x"}}"#)
}

#[test]
fn starting_shows_a_code_and_where_to_type_it() {
    let http = Script::default().answer(200, STARTED);
    let pairing = start(&http, "https://api.terramold.com/", "workshop-pi").unwrap();
    assert_eq!(pairing.user_code, "BCDF-GHJK");
    assert_eq!(pairing.verification_uri, "https://terramold.com/ligar");
    assert_eq!(pairing.interval, Duration::from_secs(5));
    let posts = http.posts.borrow();
    assert_eq!(
        posts[0].0,
        "https://api.terramold.com/v1/terramold/sites/device_authorization"
    );
    assert_eq!(
        posts[0].1,
        vec![("name".to_string(), "workshop-pi".to_string())]
    );
}

#[test]
fn every_answer_of_the_token_endpoint_is_understood() {
    for (status, body, want) in [
        (400, oauth("authorization_pending"), Poll::Pending),
        (400, oauth("slow_down"), Poll::SlowDown),
        (400, oauth("access_denied"), Poll::Denied),
        (400, oauth("expired_token"), Poll::Expired),
    ] {
        let http = Script::default().answer(status, &body);
        let got =
            terramold_service::pair::poll(&http, "https://api.terramold.com", "tmd_x").unwrap();
        assert_eq!(got, want);
    }
    let http = Script::default().answer(500, "oops");
    assert!(terramold_service::pair::poll(&http, "https://api.terramold.com", "tmd_x").is_err());
}

fn pairing() -> Pairing {
    serde_json::from_str(STARTED).unwrap()
}

#[test]
fn pairing_waits_politely_until_the_person_approves() {
    let http = Script::default()
        .answer(400, &oauth("authorization_pending"))
        .answer(400, &oauth("slow_down"))
        .answer(200, TOKENS);
    let mut slept = Vec::new();
    let credential = pair(&http, "https://api.terramold.com", &pairing(), &mut |d| {
        slept.push(d)
    })
    .unwrap();

    assert_eq!(credential.access, "tms_a");
    assert_eq!(credential.refresh, "tmt_r");
    assert_eq!(credential.site_id, "0193f2a0-5b7e-7c3d-9a41-6f2e8d1c4b60");
    assert_eq!(
        slept,
        vec![
            Duration::from_secs(5),
            Duration::from_secs(5),
            Duration::from_secs(10)
        ],
        "a slow_down adds five seconds for good"
    );
    let posts = http.posts.borrow();
    assert_eq!(
        posts[0].0,
        "https://api.terramold.com/v1/terramold/sites/token"
    );
    assert!(posts[0].1.contains(&(
        "grant_type".to_string(),
        "urn:ietf:params:oauth:grant-type:device_code".to_string()
    )));
}

#[test]
fn pairing_stops_when_the_person_says_no_or_time_runs_out() {
    let http = Script::default().answer(400, &oauth("access_denied"));
    let error = pair(&http, "https://api.terramold.com", &pairing(), &mut |_| {}).unwrap_err();
    assert!(error.contains("said no"), "{error}");

    let http = Script::default().answer(400, &oauth("expired_token"));
    let error = pair(&http, "https://api.terramold.com", &pairing(), &mut |_| {}).unwrap_err();
    assert!(error.contains("expired"), "{error}");
}

#[test]
fn a_refresh_gives_new_tokens() {
    let http = Script::default().answer(200, TOKENS);
    let credential = refresh(&http, "https://api.terramold.com", "tmt_old").unwrap();
    assert_eq!(credential.refresh, "tmt_r");
    assert!(
        http.posts.borrow()[0]
            .1
            .contains(&("refresh_token".to_string(), "tmt_old".to_string()))
    );

    let http = Script::default().answer(400, &oauth("invalid_grant"));
    let error = refresh(&http, "https://api.terramold.com", "tmt_old").unwrap_err();
    assert!(error.contains("pair"), "{error}");
}

#[test]
fn the_credential_is_saved_for_this_user_only() {
    let dir = std::env::temp_dir().join(format!("terramold-pair-{}", std::process::id()));
    let path = dir.join("credential.json");
    let credential = Credential {
        site_id: "s1".into(),
        access: "tms_a".into(),
        refresh: "tmt_r".into(),
    };
    save(&path, &credential).unwrap();
    assert_eq!(load(&path).unwrap(), Some(credential));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(load(&path).unwrap(), None);
}
