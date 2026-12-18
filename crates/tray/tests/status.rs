//! Reading the agent's status from its console.

use terramold_tray::status::{Account, View, parse};

#[test]
fn the_console_status_is_read() {
    let view = parse(
        r#"{"machines":[{"name":"cnc","firmware":"grbl","connected":true,"phase":"Idle","message":null}],
            "account":{"state":"pairing","code":"BCDF-GHJK","url":"https://terramold.com/ligar?code=BCDF-GHJK"}}"#,
    );
    let View::Running(status) = view else {
        panic!("{view:?}")
    };
    assert_eq!(status.machines[0].name, "cnc");
    assert_eq!(
        status.account,
        Account::Pairing {
            code: "BCDF-GHJK".into(),
            url: "https://terramold.com/ligar?code=BCDF-GHJK".into()
        }
    );
}

#[test]
fn an_older_agent_without_an_account_reads_as_unpaired() {
    let View::Running(status) = parse(r#"{"machines":[]}"#) else {
        panic!()
    };
    assert_eq!(status.account, Account::Unpaired);
}

#[test]
fn an_answer_that_is_not_a_status_means_the_agent_is_unreachable() {
    assert_eq!(parse("<html>"), View::Unreachable);
}

#[test]
fn only_links_to_terramold_or_this_computer_are_opened() {
    use terramold_tray::status::safe_link;
    assert!(safe_link("https://terramold.com/ligar?code=A"));
    assert!(safe_link("http://127.0.0.1:7878/"));
    assert!(!safe_link("https://evil.example/terramold.com"));
    assert!(!safe_link("file:///etc/passwd"));
    assert!(!safe_link("https://terramold.com.evil.example/"));
}
