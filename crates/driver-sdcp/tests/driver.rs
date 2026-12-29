//! The SDCP driver against a resin printer that answers like an Elegoo
//! Saturn or Mars on the local network.

use serde_json::{Value, json};
use terramold_driver::{AttemptState, Driver, DriverError, StagedInput, StartOutcome};
use terramold_driver_sdcp::{Link, LinkError, SdcpConfig, SdcpDriver, attempt_file};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Lease, MachinePhase, digest};

#[derive(Default)]
struct Printer {
    status: Value,
    commands: Vec<(u32, Value)>,
    files: Vec<(String, Vec<u8>)>,
    ack: u64,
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

    fn command(&mut self, cmd: u32, data: Value) -> Result<Value, LinkError> {
        if self.offline {
            return Err(LinkError::NotDelivered("no answer".into()));
        }
        if self.lose_commands {
            return Err(LinkError::Lost("connection dropped".into()));
        }
        self.commands.push((cmd, data));
        Ok(json!({ "Ack": self.ack }))
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        self.files.push((name.to_owned(), bytes.to_vec()));
        Ok(())
    }
}

impl Printer {
    fn state(&mut self, current: &[u32], print: u32, file: &str, layer: u32, error: u32) {
        self.status = json!({ "Status": {
            "CurrentStatus": current,
            "PrintInfo": {
                "Status": print, "CurrentLayer": layer, "TotalLayer": 200,
                "Filename": file, "ErrorNumber": error, "TaskId": "t"
            }
        }});
    }
}

const SLICED: &[u8] = b"\x07\x00\x00\x00V3.0 sliced resin layers";

fn input() -> StagedInput {
    StagedInput {
        name: "layers".into(),
        digest: digest::sha256(SLICED),
        bytes: SLICED.to_vec(),
    }
}

fn driver() -> SdcpDriver<Printer> {
    let mut printer = Printer::default();
    printer.state(&[0], 0, "", 0, 0);
    SdcpDriver::new(
        printer,
        SdcpConfig {
            extension: "goo".into(),
        },
    )
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/saturn".into(),
        job: "mini".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "mini",
        "saturn",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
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

    let file = attempt_file(&AttemptId::from("mini-1"), "goo");
    assert_eq!(d.link().files, [(file.clone(), SLICED.to_vec())]);
    assert_eq!(
        d.link().commands,
        [(128, json!({ "Filename": file, "StartLayer": 0 }))]
    );
    assert_eq!(d.start(&permit("mini-1"), "layers"), StartOutcome::Accepted);
    assert_eq!(d.link().commands.len(), 1, "a start is sent at most once");
}

#[test]
fn our_print_is_followed_layer_by_layer_to_its_end() {
    let mut d = driver();
    let file = attempt_file(&AttemptId::from("mini-1"), "goo");
    d.link_mut().state(&[1], 3, &file, 50, 0);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("mini-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.25).abs() < 1e-9);

    d.link_mut().state(&[0], 9, &file, 200, 0);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert_eq!(seen.attempt.unwrap().state, AttemptState::Succeeded);
}

#[test]
fn a_paused_or_stopped_print_is_reported_as_such() {
    let mut d = driver();
    let file = attempt_file(&AttemptId::from("mini-1"), "goo");
    d.link_mut().state(&[1], 6, &file, 80, 0);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Paused);
    assert_eq!(seen.attempt.unwrap().state, AttemptState::Paused);

    d.link_mut().state(&[0], 8, &file, 80, 0);
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );

    d.link_mut().state(&[0], 8, &file, 0, 5);
    assert_eq!(
        d.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed {
            reason: "MachineModelMismatch".into()
        }
    );
}

#[test]
fn a_print_someone_else_started_is_left_alone() {
    let mut d = driver();
    d.link_mut().state(&[1], 3, "benchy.goo", 10, 0);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    assert!(seen.attempt.is_none());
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
fn the_printer_s_refusal_is_a_rejection() {
    let mut d = driver();
    d.stage(&input()).unwrap();
    d.link_mut().ack = 6;
    assert_eq!(
        d.start(&permit("mini-1"), "layers"),
        StartOutcome::Rejected {
            reason: "UnknownFormat".into()
        }
    );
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
fn pause_resume_and_stop_reach_only_our_print() {
    let mut d = driver();
    let ours = AttemptId::from("mini-1");
    let file = attempt_file(&ours, "goo");
    d.link_mut().state(&[1], 3, &file, 10, 0);
    d.pause(&ours).unwrap();
    d.link_mut().state(&[1], 6, &file, 10, 0);
    d.resume(&ours).unwrap();
    d.cancel(&ours).unwrap();
    let commands: Vec<u32> = d.link().commands.iter().map(|(c, _)| *c).collect();
    assert_eq!(commands, [129, 131, 130]);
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
