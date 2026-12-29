//! Tool versions, the built-in catalog and site tool files.

use terramold_prepare::catalog;
use terramold_prepare::version::{Version, VersionReq};
use terramold_prepare::{GcodePreparer, Registry};

#[test]
fn versions_compare_numerically() {
    assert!(Version::parse("2.10.0").unwrap() > Version::parse("2.9.1").unwrap());
    assert_eq!(
        Version::find_in("OrcaSlicer-2.3.1-beta"),
        Version::parse("2.3.1")
    );
    assert_eq!(
        Version::find_in("svg2gcode 0.0.17"),
        Version::parse("0.0.17")
    );
}

#[test]
fn requirements_accept_exact_versions_and_ranges() {
    let v = Version::parse("2.3.1").unwrap();
    assert!(VersionReq::parse("2.3.1").unwrap().matches(&v));
    assert!(VersionReq::parse(">=2.3.0").unwrap().matches(&v));
    assert!(VersionReq::parse(">=2.0, <3").unwrap().matches(&v));
    assert!(!VersionReq::parse("<2.3").unwrap().matches(&v));
    assert!(!VersionReq::parse("2.3.0").unwrap().matches(&v));
    assert!(VersionReq::parse("").is_err());
    assert!(VersionReq::parse(">=two").is_err());
}

#[test]
fn the_catalog_covers_the_common_tools() {
    let types: Vec<String> = catalog::built_in()
        .into_iter()
        .map(|s| s.preparer_type)
        .collect();
    for t in [
        "svg2gcode",
        "orcaslicer",
        "prusaslicer",
        "superslicer",
        "curaengine",
        "kirimoto",
        "uvtools",
        "openresin",
    ] {
        assert!(types.iter().any(|x| x == t), "missing {t}");
    }
}

#[test]
fn every_catalog_entry_names_its_input_and_output() {
    for s in catalog::built_in() {
        assert!(
            s.args.iter().any(|a| a.contains("{input}")),
            "{}",
            s.preparer_type
        );
        assert!(
            s.args
                .iter()
                .any(|a| a.contains("{output}") || a.contains("{outputDir}")),
            "{}",
            s.preparer_type
        );
        assert!(!s.accepts.is_empty());
    }
}

#[test]
fn site_tool_files_add_to_and_override_the_catalog() {
    let dir = std::env::temp_dir().join(format!("terramold-catalog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("pcb.json"),
        r#"{"type":"example.com/pcb2gcode","processes":["cnc"],"accepts":["application/x-gerber"],
            "produces":"text/x-gcode","program":"pcb2gcode","args":["--front={input}","--output-dir={outputDir}"]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("orca.json"),
        r#"{"type":"orcaslicer","processes":["fdm"],"accepts":["model/stl"],
            "produces":"text/x-gcode","program":"/opt/orca/orca-slicer","args":["{input}","{outputDir}"]}"#,
    )
    .unwrap();
    let specs = catalog::with_site_tools(&dir).unwrap();
    assert!(
        specs
            .iter()
            .any(|s| s.preparer_type == "example.com/pcb2gcode")
    );
    let orca: Vec<_> = specs
        .iter()
        .filter(|s| s.preparer_type == "orcaslicer")
        .collect();
    assert_eq!(orca.len(), 1);
    assert_eq!(orca[0].program.to_str().unwrap(), "/opt/orca/orca-slicer");
}

#[test]
fn a_bad_tool_file_names_the_file() {
    let dir = std::env::temp_dir().join(format!("terramold-catalog-bad-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("broken.json"), "{").unwrap();
    let err = catalog::with_site_tools(&dir).unwrap_err();
    assert!(err.to_string().contains("broken.json"), "{err}");
}

#[test]
fn the_registry_finds_a_preparer_by_type_and_version() {
    let mut registry = Registry::default();
    registry.add(Box::new(GcodePreparer));
    assert!(registry.find("gcode", None).is_some());
    assert!(
        registry
            .find("gcode", Some(&VersionReq::parse(">=0.0.0").unwrap()))
            .is_some()
    );
    assert!(
        registry
            .find("gcode", Some(&VersionReq::parse(">=9").unwrap()))
            .is_none()
    );
    assert!(registry.find("orcaslicer", None).is_none());
}

#[test]
fn fdm_slicers_know_the_names_of_machine_bound_settings() {
    for s in catalog::built_in() {
        if ["orcaslicer", "prusaslicer", "superslicer", "curaengine"]
            .contains(&s.preparer_type.as_str())
        {
            assert!(
                s.setting_names.contains_key("nozzleDiameter"),
                "{} cannot adapt the nozzle",
                s.preparer_type
            );
            assert!(
                s.setting_names.contains_key("layerHeight"),
                "{}",
                s.preparer_type
            );
        }
    }
}
