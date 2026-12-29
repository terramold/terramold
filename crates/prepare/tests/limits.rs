//! Checks of analyzed programs against machine limits.

use terramold_prepare::gcode::analyze;
use terramold_prepare::limits::{Envelope, MachineProfile, Violation};

fn router() -> MachineProfile {
    MachineProfile {
        envelope: Envelope::from_size(300.0, 180.0, 45.0).with_z_below(-45.0),
        max_feed_rate: Some(1000.0),
        max_spindle_speed: Some(10000.0),
        ..MachineProfile::default()
    }
}

#[test]
fn a_file_inside_every_limit_passes() {
    let a = analyze("G90\nM3 S9000\nG1 X100 Y100 Z-3 F800\n");
    assert!(router().check(&a).is_empty());
}

#[test]
fn spindle_above_the_limit_names_its_line() {
    let a = analyze("G90\nM3 S12000\n");
    let v = router().check(&a);
    assert_eq!(
        v,
        vec![Violation::SpindleSpeed {
            requested: 12000.0,
            limit: 10000.0,
            line: 2
        }]
    );
}

#[test]
fn motion_outside_the_work_area_is_rejected() {
    let a = analyze("G90\nG1 X10 Y184 F100\n");
    let v = router().check(&a);
    assert!(
        matches!(v.as_slice(), [Violation::OutsideWorkArea { axis: 'y', .. }]),
        "{v:?}"
    );
}

#[test]
fn feed_above_the_limit_is_rejected() {
    let a = analyze("G1 X1 F1500\n");
    assert!(matches!(
        router().check(&a).as_slice(),
        [Violation::FeedRate { .. }]
    ));
}

#[test]
fn laser_power_is_checked_as_a_fraction_of_the_maximum_s() {
    let laser = MachineProfile {
        envelope: Envelope::from_size(400.0, 300.0, 1.0),
        laser_max_s: Some(1000.0),
        max_power_fraction: Some(0.8),
        ..MachineProfile::default()
    };
    let a = analyze("M4 S900\nG1 X1 F100\n");
    assert!(matches!(
        laser.check(&a).as_slice(),
        [Violation::LaserPower { .. }]
    ));
}

#[test]
fn heater_targets_use_the_fdm_limits() {
    let printer = MachineProfile {
        envelope: Envelope::from_size(250.0, 210.0, 220.0),
        max_nozzle_temperature: Some(280.0),
        max_bed_temperature: Some(110.0),
        ..MachineProfile::default()
    };
    let a = analyze("M104 S300\nM140 S60\n");
    assert!(matches!(
        printer.check(&a).as_slice(),
        [Violation::NozzleTemperature { .. }]
    ));
}

#[test]
fn violations_read_as_one_message() {
    let a = analyze("G90\nM3 S12000\nG1 Y184 F100\n");
    let text = Violation::describe_all(&router().check(&a));
    assert!(
        text.contains("Line 2 commands 12000 rpm; the limit is 10000."),
        "{text}"
    );
    assert!(text.contains("Motion reaches Y 184 mm"), "{text}");
}
