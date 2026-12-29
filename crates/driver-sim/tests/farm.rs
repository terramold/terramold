//! A simulated machine can run on the wall clock, faster than real time,
//! and a farm of them fails now and then, the same way for the same seed.

use std::cell::Cell;
use std::rc::Rc;

use terramold_driver::{AttemptState, Driver, StagedInput, StartOutcome};
use terramold_driver_sim::farm::{Clock, Paced, random_faults};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::permit::StartPermit;
use terramold_model::{Conditions, Lease, MachinePhase, digest};

/// A clock the test moves by hand.
#[derive(Clone, Default)]
struct HandClock(Rc<Cell<f64>>);

impl HandClock {
    fn wait(&self, seconds: f64) {
        self.0.set(self.0.get() + seconds);
    }
}

impl Clock for HandClock {
    fn now(&self) -> f64 {
        self.0.get()
    }
}

fn input() -> StagedInput {
    StagedInput {
        name: "part".into(),
        digest: digest::sha256(b"G28\n"),
        bytes: b"G28\n".to_vec(),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/lab".into(),
        job: "job".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "job",
        "sim",
        &[],
        &Conditions::default(),
        attempt.into(),
    )
    .unwrap()
}

#[test]
fn a_paced_machine_follows_the_clock_times_its_speed() {
    let clock = HandClock::default();
    let sim = SimulatedMachine::new(SimConfig {
        attempt_duration: 600.0,
        faults: Vec::new(),
    });
    let mut machine = Paced::new(sim, clock.clone(), 60.0);
    machine.stage(&input()).unwrap();
    assert_eq!(machine.start(&permit("a1"), "part"), StartOutcome::Accepted);

    clock.wait(5.0);
    let seen = machine.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let progress = seen.attempt.unwrap().progress;
    assert!(
        (progress - 0.5).abs() < 1e-9,
        "5 s at 60x is half of 10 min"
    );

    clock.wait(5.0);
    let seen = machine.observe().unwrap();
    assert_eq!(seen.attempt.unwrap().state, AttemptState::Succeeded);
    assert_eq!(seen.phase, MachinePhase::Idle);
}

#[test]
fn a_paced_machine_never_runs_backwards_or_slower_than_real_time() {
    let clock = HandClock::default();
    let sim = SimulatedMachine::new(SimConfig::default());
    let machine = Paced::new(sim, clock, 0.0);
    assert_eq!(machine.speed(), 1.0);
}

#[test]
fn the_same_seed_gives_the_same_faults() {
    assert_eq!(random_faults(7, 0.2, 200), random_faults(7, 0.2, 200));
    assert_ne!(random_faults(7, 0.2, 200), random_faults(8, 0.2, 200));
}

#[test]
fn faults_come_at_about_the_rate_asked() {
    let faults = random_faults(42, 0.1, 1000);
    let count = faults.len();
    assert!((60..=140).contains(&count), "{count} faults in 1000 starts");
    for fault in &faults {
        match fault {
            Fault::FailAttempt {
                start, at_fraction, ..
            }
            | Fault::Interrupt {
                start, at_fraction, ..
            } => {
                assert!((1..=1000).contains(start));
                assert!((0.0..1.0).contains(at_fraction));
            }
            Fault::LoseContactOnStart { start, .. } => assert!((1..=1000).contains(start)),
        }
    }
}

#[test]
fn no_rate_means_no_faults() {
    assert!(random_faults(1, 0.0, 1000).is_empty());
}
