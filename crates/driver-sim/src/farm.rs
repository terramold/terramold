//! A simulated farm: simulated machines that run on the wall clock,
//! usually faster than real time, and fail now and then.
//!
//! The agent service uses it for demos, for trying the Oficina without
//! machines, and for scheduling experiments. Faults come from a seed, so the
//! same farm fails the same way every time it runs.

use std::time::Instant;

use terramold_driver::{Description, Driver, DriverError, Observation, StagedInput, StartOutcome};
use terramold_model::AttemptId;
use terramold_model::permit::StartPermit;

use crate::{Fault, SimulatedMachine};

/// Where a paced machine reads the time, in seconds.
pub trait Clock {
    /// Seconds since some fixed moment.
    fn now(&self) -> f64;
}

/// The wall clock.
#[derive(Debug, Clone, Copy)]
pub struct WallClock(Instant);

impl Default for WallClock {
    fn default() -> Self {
        Self(Instant::now())
    }
}

impl Clock for WallClock {
    fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

/// A simulated machine whose virtual clock follows a real one, `speed`
/// times faster.
#[derive(Debug)]
pub struct Paced<C> {
    machine: SimulatedMachine,
    clock: C,
    speed: f64,
    last: f64,
}

impl<C: Clock> Paced<C> {
    /// Runs `machine` on `clock`, `speed` times faster than it. A speed
    /// below 1, or not a number, is taken as real time.
    pub fn new(machine: SimulatedMachine, clock: C, speed: f64) -> Self {
        let speed = if speed.is_finite() && speed >= 1.0 {
            speed
        } else {
            1.0
        };
        let last = clock.now();
        Self {
            machine,
            clock,
            speed,
            last,
        }
    }

    /// How many times faster than real time it runs.
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// The machine inside.
    pub fn machine(&self) -> &SimulatedMachine {
        &self.machine
    }

    fn catch_up(&mut self) -> &mut SimulatedMachine {
        let now = self.clock.now();
        let waited = (now - self.last).max(0.0);
        self.last = now;
        if waited > 0.0 {
            self.machine.advance(waited * self.speed);
        }
        &mut self.machine
    }
}

impl<C: Clock> Driver for Paced<C> {
    fn describe(&self) -> Description {
        self.machine.describe()
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        self.catch_up().observe()
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        self.catch_up().stage(input)
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        self.catch_up().start(permit, input)
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.catch_up().pause(attempt)
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.catch_up().resume(attempt)
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.catch_up().cancel(attempt)
    }
}

/// Failure reasons a farm draws from, as the FDM and resin profiles name
/// them.
const FAILURES: [&str; 4] = [
    "AdhesionFailure",
    "NozzleClog",
    "ResinTankLeak",
    "LayerShift",
];

/// Faults for the first `starts` physical starts of a machine: each start
/// goes wrong with probability `rate`, the same way for the same `seed`.
/// A third of the faults are pauses the machine asks a person to clear,
/// a sixth are lost contact, and the rest fail the attempt.
pub fn random_faults(seed: u64, rate: f64, starts: u32) -> Vec<Fault> {
    let rate = if rate.is_finite() {
        rate.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut rng = SplitMix(seed);
    let mut faults = Vec::new();
    for start in 1..=starts {
        let draw = rng.fraction();
        let kind = rng.fraction();
        let at_fraction = rng.fraction() * 0.95;
        let which = rng.next();
        if draw >= rate {
            continue;
        }
        if kind < 1.0 / 3.0 {
            faults.push(Fault::Interrupt {
                start,
                at_fraction,
                reason: Some("MaterialRunout".into()),
            });
        } else if kind < 0.5 {
            faults.push(Fault::LoseContactOnStart {
                start,
                for_seconds: 30.0,
            });
        } else {
            let reason = FAILURES[(which % FAILURES.len() as u64) as usize];
            faults.push(Fault::FailAttempt {
                start,
                at_fraction,
                reason: reason.into(),
            });
        }
    }
    faults
}

/// SplitMix64, a small generator that is enough for reproducible faults.
struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn fraction(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}
