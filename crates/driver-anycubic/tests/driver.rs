//! The Anycubic LAN driver against scripted printer answers.

use std::collections::VecDeque;

use terramold_driver::{Driver, DriverError, Operation, StartOutcome};
use terramold_driver_anycubic::{AnycubicDriver, AnycubicLink, LinkError};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase};

struct Script(VecDeque<Result<&'static str, LinkError>>, Vec<String>);

impl AnycubicLink for Script {
    fn request(&mut self, command: &str) -> Result<String, LinkError> {
        self.1.push(command.to_owned());
        self.0
            .pop_front()
            .unwrap_or(Err(LinkError::Lost("no answer".into())))
            .map(str::to_owned)
    }
}

fn driver(answers: Vec<Result<&'static str, LinkError>>) -> AnycubicDriver<Script> {
    AnycubicDriver::new(Script(answers.into(), Vec::new()))
}

const PRINTING: &str =
    "getstatus,print,Widget.pwmb/46.pwmb,2338,88,2062,51744,6844,~178mL,UV,39.38,0.05,0,end";

#[test]
fn describes_an_observed_printer() {
    let d = driver(vec![]).describe();
    assert_eq!(d.driver_type, "anycubic-lan");
    assert_eq!(d.integration, Integration::Observed);
    assert_eq!(d.operations, vec![Operation::Observe]);
}

#[test]
fn a_print_shows_its_progress_and_layers() {
    let mut d = driver(vec![Ok(PRINTING)]);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    assert!(seen.attempt.is_none(), "a person started it");
    let print = d.last_print().unwrap();
    assert_eq!(print.file, "Widget.pwmb");
    assert_eq!(print.percent, 88);
    assert_eq!(print.layer, 2062);
    assert_eq!(print.layers, 2338);
    assert_eq!(d.transport().1, vec!["getstatus"]);
}

#[test]
fn every_status_has_a_phase() {
    for (answer, phase) in [
        ("getstatus,stop\r\n,end", MachinePhase::Idle),
        ("getstatus,finish,end", MachinePhase::Idle),
        (
            "getstatus,pause,a.pwmb/1.pwmb,10,5,1,1,1,~1mL,UV,0,0.05,0,end",
            MachinePhase::Paused,
        ),
        ("getstatus,odd,end", MachinePhase::Unknown),
    ] {
        let mut d = driver(vec![Ok(answer)]);
        assert_eq!(d.observe().unwrap().phase, phase, "{answer}");
    }
}

#[test]
fn a_silent_printer_is_unreachable() {
    let mut d = driver(vec![Err(LinkError::NotDelivered("refused".into()))]);
    assert_eq!(d.observe(), Err(DriverError::Unreachable));
    let mut d = driver(vec![Ok("garbage")]);
    assert_eq!(d.observe(), Err(DriverError::Unreachable));
}

#[test]
fn it_never_starts_work() {
    let lease = Lease {
        holder: "agent/x".into(),
        job: "j".into(),
    };
    let permit = StartPermit::authorize(
        Some(&lease),
        "j",
        "mono-x",
        &[],
        &Conditions::default(),
        AttemptId::from("a1"),
    )
    .unwrap();
    let mut d = driver(vec![]);
    assert!(matches!(
        d.start(&permit, "x"),
        StartOutcome::Rejected { .. }
    ));
    assert!(d.transport().1.is_empty());
}
