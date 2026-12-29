//! What a machine has loaded, and whether that is what a Job needs.

use terramold_model::loadout::{Loadout, MaterialNeed, Slot, Source};

fn slot(index: u32, material: &str, color: Option<&str>) -> Slot {
    Slot {
        index,
        material: material.into(),
        color: color.map(str::to_owned),
        source: Source::Driver,
    }
}

fn need(material: &str, color: Option<&str>) -> MaterialNeed {
    MaterialNeed {
        material: material.into(),
        color: color.map(str::to_owned),
    }
}

#[test]
fn a_job_without_materials_fits_any_loadout() {
    assert!(Loadout::default().satisfies(&[]));
}

#[test]
fn every_material_must_be_in_some_slot() {
    let ams = Loadout {
        slots: vec![
            slot(0, "PLA", Some("#FFFFFF")),
            slot(1, "PETG", Some("#000000")),
        ],
    };
    assert!(ams.satisfies(&[need("pla", None)]));
    assert!(ams.satisfies(&[need("PLA", Some("#ffffff")), need("PETG", Some("#000000"))]));
    assert!(!ams.satisfies(&[need("PLA", Some("#FF0000"))]));
    assert!(!ams.satisfies(&[need("ABS", None)]));
}

#[test]
fn two_needs_cannot_share_one_slot() {
    let one = Loadout {
        slots: vec![slot(0, "PLA", Some("#FFFFFF"))],
    };
    assert!(!one.satisfies(&[need("PLA", None), need("PLA", None)]));
}

#[test]
fn colours_match_with_or_without_the_hash_and_short_forms() {
    let l = Loadout {
        slots: vec![slot(0, "PLA", Some("fff"))],
    };
    assert!(l.satisfies(&[need("PLA", Some("#FFFFFF"))]));
}

#[test]
fn it_reads_and_writes_the_specification_shape() {
    let l: Loadout = serde_json::from_str(
        r##"{ "slots": [ { "index": 2, "material": "PETG", "color": "#00AE42", "source": "operator" } ] }"##,
    )
    .unwrap();
    assert_eq!(l.slots[0].source, Source::Operator);
    let back = serde_json::to_value(&l).unwrap();
    assert_eq!(back["slots"][0]["material"], "PETG");
}
