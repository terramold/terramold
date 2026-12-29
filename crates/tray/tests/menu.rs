//! What the menu shows for each state of the agent.

use terramold_tray::menu::{Action, Entry, Strings, entries};
use terramold_tray::status::{Account, Machine, Status, View};

fn running(account: Account, machines: Vec<Machine>) -> View {
    View::Running(Status { machines, account })
}

fn labels(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| match e {
            Entry::Item { label, .. } => label.clone(),
            Entry::Separator => "---".into(),
        })
        .collect()
}

fn action_of(entries: &[Entry], label: &str) -> Option<Action> {
    entries.iter().find_map(|e| match e {
        Entry::Item {
            label: l, action, ..
        } if l == label => action.clone(),
        _ => None,
    })
}

fn cnc() -> Machine {
    Machine {
        name: "cnc-3018".into(),
        firmware: "grbl".into(),
        connected: true,
        phase: "Idle".into(),
        message: None,
    }
}

#[test]
fn an_unpaired_computer_offers_to_connect_to_an_account() {
    let s = Strings::for_locale("en-US");
    let menu = entries(&running(Account::Unpaired, vec![cnc()]), &s);
    assert_eq!(
        labels(&menu),
        [
            "Not connected to an account",
            "Connect to my account…",
            "---",
            "cnc-3018 · Idle",
            "Find machines",
            "---",
            "Open the panel",
            "Quit Terramold",
        ]
    );
    assert_eq!(
        action_of(&menu, "Connect to my account…"),
        Some(Action::Pair)
    );
    assert_eq!(action_of(&menu, "cnc-3018 · Idle"), None);
    assert_eq!(
        action_of(&menu, "Find machines"),
        Some(Action::FindMachines)
    );
}

#[test]
fn a_pairing_shows_the_code_and_the_page_to_type_it() {
    let s = Strings::for_locale("pt-BR");
    let url = "https://terramold.com/ligar?code=BCDF-GHJK";
    let menu = entries(
        &running(
            Account::Pairing {
                code: "BCDF-GHJK".into(),
                url: url.into(),
            },
            vec![],
        ),
        &s,
    );
    let shown = labels(&menu);
    assert_eq!(shown[0], "Código para ligar: BCDF-GHJK");
    assert_eq!(shown[1], "Abrir terramold.com/ligar");
    assert_eq!(
        action_of(&menu, "Abrir terramold.com/ligar"),
        Some(Action::Open(url.into()))
    );
    assert!(shown.contains(&"Nenhuma máquina encontrada".to_string()));
    assert!(shown.contains(&"Procurar máquinas".to_string()));
}

#[test]
fn a_paired_computer_lists_its_machines_and_their_trouble() {
    let s = Strings::for_locale("pt_BR.UTF-8");
    let mut offline = cnc();
    offline.name = "p1s".into();
    offline.connected = false;
    offline.message = Some("192.168.0.40 did not answer".into());
    let menu = entries(&running(Account::Paired, vec![cnc(), offline]), &s);
    let shown = labels(&menu);
    assert_eq!(shown[0], "Ligado à sua conta");
    assert!(!shown.iter().any(|l| l.starts_with("Ligar")));
    assert!(shown.contains(&"cnc-3018 · Idle".to_string()));
    assert!(
        shown.contains(&"p1s · Sem conexão".to_string()),
        "{shown:?}"
    );
}

#[test]
fn a_failed_pairing_says_why_and_offers_to_try_again() {
    let s = Strings::for_locale("en");
    let menu = entries(
        &running(
            Account::Failed {
                message: "The code expired. Start pairing again.".into(),
            },
            vec![],
        ),
        &s,
    );
    let shown = labels(&menu);
    assert_eq!(shown[0], "The code expired. Start pairing again.");
    assert_eq!(
        action_of(&menu, "Connect to my account…"),
        Some(Action::Pair)
    );
}

#[test]
fn when_the_agent_is_not_running_it_offers_to_start_it() {
    let s = Strings::for_locale("en");
    let menu = entries(&View::Unreachable, &s);
    let shown = labels(&menu);
    assert_eq!(shown[0], "The agent is not running");
    assert_eq!(
        action_of(&menu, "Start the agent"),
        Some(Action::StartAgent)
    );
    assert_eq!(action_of(&menu, "Quit Terramold"), Some(Action::Quit));
}

#[test]
fn unknown_languages_fall_back_to_english() {
    assert_eq!(Strings::for_locale("ja-JP").quit, "Quit Terramold");
    assert_eq!(Strings::for_locale("").quit, "Quit Terramold");
}

#[test]
fn every_language_says_the_agent_is_starting() {
    for lang in ["en_US", "pt_BR"] {
        assert!(!Strings::for_locale(lang).starting.is_empty());
    }
}
