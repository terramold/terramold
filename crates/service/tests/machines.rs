//! Every kind of machine the agent drives can be described in site.json
//! and opened by the service.

use terramold_driver::Driver;
use terramold_model::MachinePhase;
use terramold_service::config::{Connection, Dialect, MachineConfig, SiteConfig};
use terramold_service::run::open_machine;

fn site(json: &str) -> SiteConfig {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}: {json}"))
}

fn machine(json: &str) -> MachineConfig {
    site(&format!(r#"{{ "machines": [ {json} ] }}"#))
        .machines
        .remove(0)
}

#[test]
fn printers_with_a_web_api_are_reached_by_url() {
    for (dialect, expected) in [
        ("moonraker", Dialect::Moonraker),
        ("octoprint", Dialect::OctoPrint),
        ("prusalink", Dialect::PrusaLink),
        ("duet", Dialect::Duet),
    ] {
        let m = machine(&format!(
            r#"{{ "name": "p", "dialect": "{dialect}",
                 "connection": {{ "http": {{ "url": "http://printer.local" }} }} }}"#
        ));
        assert_eq!(m.dialect, expected);
        assert!(matches!(m.connection, Connection::Http { .. }));
    }
}

#[test]
fn keys_and_passwords_never_show_in_logs() {
    let m = machine(
        r#"{ "name": "mk4", "dialect": "prusalink",
             "connection": { "http": { "url": "http://mk4.local", "user": "maker",
                                       "password": "hunter22", "apiKey": "k3y-123" } } }"#,
    );
    let shown = format!("{m:?}");
    assert!(
        !shown.contains("hunter22") && !shown.contains("k3y-123"),
        "{shown}"
    );
    let ff = machine(
        r#"{ "name": "ad5m", "dialect": "flashforge",
             "connection": { "flashforge": { "host": "10.0.0.7", "serial": "SN1", "checkCode": "c0de99" } } }"#,
    );
    assert!(!format!("{ff:?}").contains("c0de99"));
}

#[test]
fn every_other_kind_has_its_own_connection() {
    for json in [
        r#"{ "name": "a", "dialect": "flashforge", "connection": { "flashforge": { "host": "10.0.0.7" } } }"#,
        r#"{ "name": "b", "dialect": "chitu", "connection": { "chitu": { "host": "10.0.0.8", "extension": "photon" } } }"#,
        r#"{ "name": "c", "dialect": "anycubic", "connection": { "anycubic": { "host": "10.0.0.9" } } }"#,
        r#"{ "name": "d", "dialect": "formlabs", "connection": { "preform": { "printer": "Form4-CalmBear" } } }"#,
        r#"{ "name": "e", "dialect": "bambu-connect", "connection": { "bambuConnect": {} } }"#,
        r#"{ "name": "f", "dialect": "simulated", "connection": { "simulated": {} } }"#,
    ] {
        machine(json);
    }
    let d = machine(
        r#"{ "name": "d", "dialect": "formlabs", "connection": { "preform": { "printer": "Form4-CalmBear" } } }"#,
    );
    assert_eq!(
        d.connection,
        Connection::PreForm {
            url: "http://127.0.0.1:44388".into(),
            printer: "Form4-CalmBear".into(),
        }
    );
}

#[test]
fn a_simulated_machine_runs_fast_by_default_and_fails_only_when_asked() {
    let m =
        machine(r#"{ "name": "sim", "dialect": "simulated", "connection": { "simulated": {} } }"#);
    assert_eq!(
        m.connection,
        Connection::Simulated {
            attempt_seconds: 600.0,
            speed: 60.0,
            failure_rate: 0.0,
            seed: 1,
        }
    );
    let (mut driver, pin) = open_machine(&m, None).unwrap();
    assert!(pin.is_none());
    assert_eq!(driver.describe().driver_type, "simulator");
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Idle);
}

#[test]
fn a_firmware_and_a_connection_that_do_not_go_together_are_refused() {
    let m = machine(
        r#"{ "name": "x", "dialect": "moonraker", "connection": { "serial": { "path": "/dev/ttyUSB0" } } }"#,
    );
    let err = open_machine(&m, None).err().unwrap();
    assert!(err.contains("moonraker"), "{err}");
    let m = machine(
        r#"{ "name": "y", "dialect": "grbl", "connection": { "http": { "url": "http://x.local" } } }"#,
    );
    assert!(open_machine(&m, None).is_err());
}

#[test]
fn a_network_printer_opens_without_contacting_it_first() {
    // Web APIs are contacted when observed, so opening never blocks.
    for json in [
        r#"{ "name": "a", "dialect": "moonraker", "connection": { "http": { "url": "http://127.0.0.1:9" } } }"#,
        r#"{ "name": "b", "dialect": "octoprint", "connection": { "http": { "url": "http://127.0.0.1:9", "apiKey": "k" } } }"#,
        r#"{ "name": "c", "dialect": "prusalink", "connection": { "http": { "url": "http://127.0.0.1:9", "user": "maker", "password": "p" } } }"#,
        r#"{ "name": "d", "dialect": "duet", "connection": { "http": { "url": "http://127.0.0.1:9" } } }"#,
        r#"{ "name": "e", "dialect": "flashforge", "connection": { "flashforge": { "host": "127.0.0.1", "serial": "S", "checkCode": "C" } } }"#,
        r#"{ "name": "f", "dialect": "anycubic", "connection": { "anycubic": { "host": "127.0.0.1" } } }"#,
        r#"{ "name": "g", "dialect": "formlabs", "connection": { "preform": { "url": "http://127.0.0.1:9", "printer": "F" } } }"#,
        r#"{ "name": "h", "dialect": "bambu-connect", "connection": { "bambuConnect": {} } }"#,
        r#"{ "name": "i", "dialect": "chitu", "connection": { "chitu": { "host": "127.0.0.1" } } }"#,
    ] {
        let m = machine(json);
        let (mut driver, _) = open_machine(&m, None).unwrap_or_else(|e| panic!("{json}: {e}"));
        let _ = driver.observe();
    }
}

#[test]
fn the_example_simulated_farm_opens_every_machine() {
    let text = include_str!("../../../examples/simulated-farm.json");
    let farm: SiteConfig = serde_json::from_str(text).unwrap();
    assert_eq!(farm.machines.len(), 6);
    for m in &farm.machines {
        assert_eq!(m.dialect, Dialect::Simulated);
        let setup = farm.setup.get(&m.name);
        assert!(setup.is_some(), "{} has a setup", m.name);
        let (mut driver, _) = open_machine(m, setup).unwrap();
        assert_eq!(driver.observe().unwrap().phase, MachinePhase::Idle);
    }
}
