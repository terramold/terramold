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
