//! The site configuration file.

use terramold_service::config::{Connection, Dialect, SiteConfig};

#[test]
fn a_site_lists_its_machines_and_how_to_reach_them() {
    let config: SiteConfig = serde_json::from_str(
        r#"{
            "machines": [
                { "name": "cnc-3018", "dialect": "grbl",
                  "connection": { "serial": { "path": "/dev/cu.wchusbserial1420" } },
                  "maxSpindleSpeed": 1000 }
            ]
        }"#,
    )
    .unwrap();
    let cnc = &config.machines[0];
    assert_eq!(cnc.name, "cnc-3018");
    assert_eq!(cnc.dialect, Dialect::Grbl);
    assert_eq!(
        cnc.connection,
        Connection::Serial {
            path: "/dev/cu.wchusbserial1420".into(),
            baud_rate: 115_200
        }
    );
    assert_eq!(config.console.address.to_string(), "127.0.0.1:7878");
}

#[test]
fn an_empty_site_is_valid() {
    let config: SiteConfig = serde_json::from_str("{}").unwrap();
    assert!(config.machines.is_empty());
}

#[test]
fn an_unknown_firmware_is_refused() {
    let err = serde_json::from_str::<SiteConfig>(
        r#"{ "machines": [ { "name": "x", "dialect": "smoothie",
             "connection": { "serial": { "path": "/dev/ttyUSB0" } } } ] }"#,
    );
    assert!(err.is_err());
}

#[test]
fn the_config_file_lives_in_the_usual_place_for_the_system() {
    let path = terramold_service::config::default_path("/home/ana");
    let text = path.to_string_lossy();
    if cfg!(target_os = "macos") {
        assert_eq!(
            text,
            "/home/ana/Library/Application Support/Terramold/site.json"
        );
    } else {
        assert_eq!(text, "/home/ana/.config/terramold/site.json");
    }
}

#[test]
fn found_machines_join_the_site_once() {
    use terramold_service::config::add_found;

    let mut config = SiteConfig::default();
    let added = add_found(
        &mut config,
        &[
            ("/dev/cu.wchusbserial1420".into(), Dialect::Grbl),
            ("/dev/cu.usbmodem1101".into(), Dialect::Marlin),
        ],
        115_200,
    );
    assert_eq!(added, 2);
    assert_eq!(config.machines[0].name, "grbl-1");
    assert_eq!(config.machines[1].name, "marlin-1");
    assert_eq!(config.machines[0].max_spindle_speed, None);

    let again = add_found(
        &mut config,
        &[
            ("/dev/cu.wchusbserial1420".into(), Dialect::Grbl),
            ("/dev/cu.usbserial-2".into(), Dialect::Grbl),
        ],
        115_200,
    );
    assert_eq!(again, 1, "a known path is not added twice");
    assert_eq!(config.machines[2].name, "grbl-2");
}

#[test]
fn a_saved_site_reads_back_the_same() {
    use terramold_service::config::{load, save};

    let dir = std::env::temp_dir().join(format!("terramold-save-{}", std::process::id()));
    let path = dir.join("nested/site.json");
    let mut config = SiteConfig::default();
    terramold_service::config::add_found(
        &mut config,
        &[("/dev/cu.wchusbserial1420".into(), Dialect::Grbl)],
        115_200,
    );
    save(&path, &config).unwrap();
    assert_eq!(load(&path).unwrap(), config);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_bambu_printer_is_reached_on_the_local_network() {
    let config: SiteConfig = serde_json::from_str(
        r#"{ "machines": [ { "name": "p1s", "dialect": "bambu",
             "connection": { "bambuLan": { "host": "192.168.0.40",
                 "serial": "01P00A000000000", "accessCode": "12345678" } } } ] }"#,
    )
    .unwrap();
    let p1s = &config.machines[0];
    assert_eq!(p1s.dialect, Dialect::Bambu);
    assert_eq!(
        p1s.connection,
        Connection::BambuLan {
            host: "192.168.0.40".into(),
            serial: "01P00A000000000".into(),
            access_code: "12345678".into(),
            certificate_sha256: None,
        }
    );
    assert!(
        !format!("{p1s:?}").contains("12345678"),
        "the access code never shows in logs"
    );
}

#[cfg(unix)]
#[test]
fn the_saved_file_is_readable_only_by_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!(
        "terramold-private-{}/site.json",
        std::process::id()
    ));
    terramold_service::config::save(&path, &SiteConfig::default()).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn a_controller_on_the_network_is_reached_by_address() {
    let config: SiteConfig = serde_json::from_str(
        r#"{ "machines": [ { "name": "laser", "dialect": "grbl",
             "connection": { "tcp": { "host": "fluidnc.local" } } } ] }"#,
    )
    .unwrap();
    assert_eq!(
        config.machines[0].connection,
        Connection::Tcp {
            host: "fluidnc.local".into(),
            port: 23
        }
    );
}

#[test]
fn a_resin_printer_that_speaks_sdcp_is_reached_by_address() {
    let config: SiteConfig = serde_json::from_str(
        r#"{ "machines": [ { "name": "saturn", "dialect": "sdcp",
             "connection": { "sdcp": { "host": "192.168.0.50" } } } ] }"#,
    )
    .unwrap();
    assert_eq!(config.machines[0].dialect, Dialect::Sdcp);
    assert_eq!(
        config.machines[0].connection,
        Connection::Sdcp {
            host: "192.168.0.50".into(),
            extension: "goo".into()
        }
    );
}

#[test]
fn a_halot_printer_is_reached_by_address_and_screen_password() {
    let config: SiteConfig = serde_json::from_str(
        r#"{ "machines": [ { "name": "halot", "dialect": "halot",
             "connection": { "halot": { "host": "192.168.0.60", "password": "4321" } } } ] }"#,
    )
    .unwrap();
    let halot = &config.machines[0];
    assert_eq!(halot.dialect, Dialect::Halot);
    assert_eq!(
        halot.connection,
        Connection::Halot {
            host: "192.168.0.60".into(),
            password: "4321".into(),
            extension: "cxdlpv4".into(),
        }
    );
    assert!(
        !format!("{halot:?}").contains("4321"),
        "the screen password never shows in logs"
    );
}

#[test]
fn a_machine_behind_an_adapter_board_is_reached_by_its_address_and_key() {
    let config: SiteConfig = serde_json::from_str(
        r#"{ "machines": [ { "name": "router", "dialect": "grbl",
             "connection": { "adapter": { "host": "terramold-7f3c.local",
                 "key": "0123456789abcdef0123456789abcdef" } } } ] }"#,
    )
    .unwrap();
    let router = &config.machines[0];
    assert_eq!(
        router.connection,
        Connection::Adapter {
            host: "terramold-7f3c.local".into(),
            port: 80,
            key: "0123456789abcdef0123456789abcdef".into(),
        }
    );
    let shown = format!("{:?}", router.connection);
    assert!(
        !shown.contains("0123456789abcdef"),
        "the key never shows in logs: {shown}"
    );
}

#[test]
fn remote_control_is_on_unless_turned_off() {
    let default: SiteConfig = serde_json::from_str("{}").unwrap();
    assert!(default.remote_control_allowed());
    let off: SiteConfig = serde_json::from_str(r#"{"remoteControl": false}"#).unwrap();
    assert!(!off.remote_control_allowed());
    let saved = serde_json::to_value(&default).unwrap();
    assert!(saved.get("remoteControl").is_none(), "{saved}");
}
