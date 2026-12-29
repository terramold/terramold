//! The HALOT driver against a printer that answers like a Creality HALOT
//! on its local WebSocket.

use serde_json::{Value, json};
use terramold_driver::{AttemptState, Driver, DriverError, StagedInput, StartOutcome};
use terramold_driver_halot::{
    HalotConfig, HalotDriver, Link, LinkError, attempt_file, token, upload_key,
};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Lease, MachinePhase, digest};

#[derive(Default)]
struct Printer {
    status: Value,
    commands: Vec<Value>,
    files: Vec<(String, Vec<u8>)>,
    offline: bool,
    lose_commands: bool,
}

impl Link for Printer {
    fn status(&mut self) -> Result<Value, LinkError> {
        if self.offline {
            return Err(LinkError::Unreachable("no answer".into()));
        }
        Ok(self.status.clone())
    }

    fn command(&mut self, command: Value) -> Result<Value, LinkError> {
        if self.lose_commands {
            return Err(LinkError::Lost("connection dropped".into()));
        }
        self.commands.push(command.clone());
        Ok(command)
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        self.files.push((name.to_owned(), bytes.to_vec()));
        Ok(())
    }
}

impl Printer {
    fn state(&mut self, status: &str, file: &str, layer: u32) {
        self.status = json!({
            "cmd": "GET_PRINT_STATUS", "printStatus": status, "filename": file,
            "curSliceLayer": layer, "sliceLayerCount": 400, "printRemainTime": 600
        });
    }
}

const SLICED: &[u8] = b"CXSW3DV2 sliced layers \x12\x34\x56\x78";

fn input() -> StagedInput {
    StagedInput {
        name: "layers".into(),
        digest: digest::sha256(SLICED),
        bytes: SLICED.to_vec(),
    }
}

fn driver() -> HalotDriver<Printer> {
    let mut printer = Printer::default();
    printer.state("PRINT_GENERAL", "", 0);
    HalotDriver::new(printer, HalotConfig::default())
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/halot".into(),
        job: "mini".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "mini",
        "halot",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

#[test]
fn the_token_is_the_screen_password_encrypted_as_the_printer_expects() {
    let short = token("1234", false).unwrap();
    assert_eq!(short.len(), 12, "one DES block in base64");
    assert_eq!(
        token("1234", true).unwrap(),
        short,
        "short passwords have one form"
    );
    let long = token("12345678", true).unwrap();
    assert_eq!(long.len(), 24, "two blocks for the other firmware's form");
    assert!(token("", false).is_err());
    assert!(token("123456789", false).is_err());
}

#[test]
fn the_upload_key_is_the_file_s_trailing_checksum() {
    assert_eq!(upload_key(b"ab"), "0");
    assert_eq!(upload_key(&[0, 0x12, 0x34, 0x56, 0x78]), "78563412");
    assert_eq!(upload_key(&[0x00, 0x00, 0x00, 0x80]), "-80000000");
}

#[test]
fn an_idle_printer_is_idle() {
    let mut d = driver();
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert!(seen.attempt.is_none());
}

#[test]
fn a_sliced_file_is_uploaded_under_the_attempt_s_name_and_started_once() {
    let mut d = driver();
    d.stage(&input()).unwrap();
    assert_eq!(d.start(&permit("mini-1"), "layers"), StartOutcome::Accepted);
    let file = attempt_file(&AttemptId::from("mini-1"), "cxdlpv4");
    assert_eq!(d.link().files, [(file.clone(), SLICED.to_vec())]);
    assert_eq!(
        d.link().commands,
        [json!({ "cmd": "START_PRINT", "filename": file })]
    );
    assert_eq!(d.start(&permit("mini-1"), "layers"), StartOutcome::Accepted);
    assert_eq!(d.link().commands.len(), 1, "a start is sent at most once");
}

#[test]
fn our_print_is_followed_to_its_end() {
    let mut d = driver();
    let file = attempt_file(&AttemptId::from("mini-1"), "cxdlpv4");
    d.link_mut().state("PRINT_PRINTING", &file, 100);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.25).abs() < 1e-9);

    d.link_mut().state("PRINT_COMPLETE", &file, 400);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert_eq!(seen.attempt.unwrap().state, AttemptState::Succeeded);

    d.link_mut().state("PRINT_STOP", &file, 10);
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
    d.link_mut().state("PRINT_FAIL", &file, 10);
    assert!(matches!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed { .. }
    ));
}

#[test]
fn a_print_someone_else_started_is_left_alone() {
    let mut d = driver();
    d.link_mut().state("PRINT_PRINTING", "benchy.cxdlpv4", 10);
    assert!(d.observe().unwrap().attempt.is_none());
    assert!(d.pause(&AttemptId::from("mini-1")).is_err());
    d.stage(&input()).unwrap();
    assert_eq!(
        d.start(&permit("mini-1"), "layers"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
}

#[test]
fn pause_and_resume_toggle_only_in_the_right_state() {
    let mut d = driver();
    let ours = AttemptId::from("mini-1");
    let file = attempt_file(&ours, "cxdlpv4");
    d.link_mut().state("PRINT_PRINTING", &file, 10);
    assert!(
        d.resume(&ours).is_err(),
        "resuming a running print would pause it"
    );
    d.pause(&ours).unwrap();
    d.link_mut().state("PRINT_PAUSE", &file, 10);
    assert!(
        d.pause(&ours).is_err(),
        "pausing a paused print would resume it"
    );
    d.resume(&ours).unwrap();
    d.cancel(&ours).unwrap();
    let commands: Vec<&str> = d
        .link()
        .commands
        .iter()
        .map(|c| c["cmd"].as_str().unwrap())
        .collect();
    assert_eq!(commands, ["PRINT_PAUSE", "PRINT_PAUSE", "PRINT_STOP"]);
}

#[test]
fn a_start_that_may_have_reached_the_printer_is_indeterminate() {
    let mut d = driver();
    d.stage(&input()).unwrap();
    d.link_mut().lose_commands = true;
    assert_eq!(
        d.start(&permit("mini-1"), "layers"),
        StartOutcome::Indeterminate
    );
}

#[test]
fn a_file_that_does_not_match_its_digest_is_refused() {
    let mut d = driver();
    let mut wrong = input();
    wrong.digest = digest::sha256(b"other");
    assert_eq!(d.stage(&wrong), Err(DriverError::DigestMismatch));
}

#[test]
fn an_unreachable_printer_is_reported_as_such() {
    let mut d = driver();
    d.link_mut().offline = true;
    assert_eq!(d.observe(), Err(DriverError::Unreachable));
}
