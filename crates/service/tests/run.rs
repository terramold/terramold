//! The service keeps every configured machine in view and reconnects lost
//! ones.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use terramold_driver::{Description, Driver, DriverError, Observation, StagedInput, StartOutcome};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, MachinePhase};
use terramold_service::config::{Connection, Dialect, MachineConfig};
use terramold_service::run::{Monitor, Opener};

/// A driver whose observations come from a script.
struct Scripted(VecDeque<Result<Observation, DriverError>>);

impl Driver for Scripted {
    fn describe(&self) -> Description {
        unimplemented!("not used")
    }
    fn observe(&mut self) -> Result<Observation, DriverError> {
        self.0.pop_front().unwrap_or(Err(DriverError::Unreachable))
    }
    fn stage(&mut self, _: &StagedInput) -> Result<(), DriverError> {
        unimplemented!("not used")
    }
    fn start(&mut self, _: &StartPermit, _: &str) -> StartOutcome {
        unimplemented!("not used")
    }
    fn pause(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        unimplemented!("not used")
    }
    fn resume(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        unimplemented!("not used")
    }
    fn cancel(&mut self, _: &AttemptId) -> Result<(), DriverError> {
        unimplemented!("not used")
    }
}

/// What an open returns.
type OpenResult = Result<Scripted, String>;

/// Opens scripted drivers in turn and counts the opens.
#[derive(Clone, Default)]
struct Opens(Rc<RefCell<(usize, VecDeque<OpenResult>)>>);

impl Opens {
    fn push(&self, result: OpenResult) {
        self.0.borrow_mut().1.push_back(result);
    }
    fn count(&self) -> usize {
        self.0.borrow().0
    }
}

impl Opener for Opens {
    fn open(&self, _: &MachineConfig) -> Result<Box<dyn Driver>, String> {
        let mut inner = self.0.borrow_mut();
        inner.0 += 1;
        match inner.1.pop_front() {
            Some(Ok(driver)) => Ok(Box::new(driver)),
            Some(Err(message)) => Err(message),
            None => Err("no such device".into()),
        }
    }
}

fn cnc() -> MachineConfig {
    MachineConfig {
        name: "cnc-3018".into(),
        dialect: Dialect::Grbl,
        connection: Connection::Serial {
            path: "/dev/cu.wchusbserial1420".into(),
            baud_rate: 115_200,
        },
        max_spindle_speed: Some(1000.0),
    }
}

fn idle() -> Result<Observation, DriverError> {
    Ok(Observation {
        phase: MachinePhase::Idle,
        attempt: None,
    })
}

#[test]
fn a_reachable_machine_shows_its_phase() {
    let opens = Opens::default();
    opens.push(Ok(Scripted(VecDeque::from([idle()]))));
    let mut monitor = Monitor::new(vec![cnc()], opens, 3);

    let status = monitor.tick();

    let machine = &status.machines[0];
    assert_eq!(machine.name, "cnc-3018");
    assert_eq!(machine.firmware, "grbl");
    assert!(machine.connected);
    assert_eq!(machine.phase, "Idle");
    assert_eq!(machine.message, None);
}

#[test]
fn a_machine_that_cannot_be_opened_says_why() {
    let opens = Opens::default();
    opens.push(Err("No such file or directory".into()));
    let mut monitor = Monitor::new(vec![cnc()], opens, 3);

    let status = monitor.tick();

    let machine = &status.machines[0];
    assert!(!machine.connected);
    assert_eq!(machine.phase, "Offline");
    assert!(
        machine
            .message
            .as_deref()
            .unwrap()
            .contains("No such file or directory")
    );
}

#[test]
fn a_closed_machine_is_opened_again_on_the_next_tick() {
    let opens = Opens::default();
    opens.push(Err("busy".into()));
    opens.push(Ok(Scripted(VecDeque::from([idle()]))));
    let mut monitor = Monitor::new(vec![cnc()], opens.clone(), 3);

    monitor.tick();
    let status = monitor.tick();

    assert_eq!(opens.count(), 2);
    assert!(status.machines[0].connected);
}

#[test]
fn a_silent_link_gets_time_before_it_is_reopened() {
    let opens = Opens::default();
    opens.push(Ok(Scripted(VecDeque::new())));
    let mut monitor = Monitor::new(vec![cnc()], opens.clone(), 3);

    for _ in 0..3 {
        let status = monitor.tick();
        assert!(!status.machines[0].connected);
    }
    assert_eq!(opens.count(), 1, "the link keeps its chance for 3 ticks");

    monitor.tick();
    assert_eq!(opens.count(), 2, "then the agent opens it again");
}

#[test]
fn an_empty_site_has_no_machines() {
    let mut monitor = Monitor::new(Vec::new(), Opens::default(), 3);
    assert!(monitor.tick().machines.is_empty());
}
