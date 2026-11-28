//! How lines are cleaned, framed and answered on each firmware.

use terramold_driver_serial::protocol::{Reply, grbl, marlin};

#[test]
fn removes_comments_and_blank_lines() {
    assert_eq!(marlin::clean("G1 X10 ; move"), Some("G1 X10".into()));
    assert_eq!(marlin::clean("   ; only a comment"), None);
    assert_eq!(marlin::clean(""), None);
    assert_eq!(
        grbl::clean("g1 x10 (feed) f300 ; c"),
        Some("G1 X10 F300".into())
    );
    assert_eq!(grbl::clean("(header)"), None);
}

#[test]
fn marlin_lines_carry_a_number_and_an_xor_checksum() {
    let checksum = "N1 G28".bytes().fold(0u8, |c, b| c ^ b);
    assert_eq!(marlin::frame(1, "G28"), format!("N1 G28*{checksum}\n"));
    assert_eq!(marlin::checksum("N1 G28"), checksum);
}

#[test]
fn reads_marlin_replies() {
    assert_eq!(marlin::parse("ok"), Reply::Ok);
    assert_eq!(marlin::parse("ok T:210.0 /210.0 B:60.0 /60.0"), Reply::Ok);
    assert_eq!(marlin::parse("Resend: 12"), Reply::Resend(12));
    assert_eq!(marlin::parse("rs N12"), Reply::Resend(12));
    assert_eq!(marlin::parse("echo:busy: processing"), Reply::Busy);
    assert_eq!(marlin::parse("busy: processing"), Reply::Busy);
    assert_eq!(
        marlin::parse(" T:205.3 /210.0 B:60.0 /60.0 @:127"),
        Reply::Info
    );
    assert_eq!(marlin::parse("echo:Unknown command"), Reply::Info);
    assert_eq!(
        marlin::parse("Error:checksum mismatch, Last Line: 3"),
        Reply::Info,
        "a Resend follows"
    );
    assert_eq!(
        marlin::parse("Error:Printer halted. kill() called!"),
        Reply::Fault("Printer halted. kill() called!".into())
    );
    assert_eq!(
        marlin::parse("Error:Thermal Runaway, system stopped! Heater_ID: 0"),
        Reply::Fault("Thermal Runaway, system stopped! Heater_ID: 0".into())
    );
}

#[test]
fn reads_grbl_replies() {
    assert_eq!(grbl::parse("ok"), Reply::Ok);
    assert_eq!(grbl::parse("error:20"), Reply::Fault("error:20".into()));
    assert_eq!(grbl::parse("ALARM:1"), Reply::Fault("ALARM:1".into()));
    assert_eq!(
        grbl::parse("<Idle|MPos:0.000,0.000,0.000|FS:0,0>"),
        Reply::Info
    );
    assert_eq!(grbl::parse("Grbl 1.1h ['$' for help]"), Reply::Info);
}
