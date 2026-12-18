//! Checking what a program commands against a machine's safety limits.
//!
//! The agent runs these checks on every machine input, whoever produced it
//! (section 8.4 of the specification, ADR 0004).

use serde::{Deserialize, Serialize};

use crate::gcode::{Analysis, Point};

/// The box a machine may move in, in the coordinates its programs use.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Lowest allowed coordinate on each axis.
    pub min: Point,
    /// Highest allowed coordinate on each axis.
    pub max: Point,
}

impl Envelope {
    /// An envelope from the origin to a work area of `x` by `y` by `z` millimetres.
    pub fn from_size(x: f64, y: f64, z: f64) -> Self {
        Envelope {
            min: Point::default(),
            max: Point { x, y, z },
        }
    }

    /// Allows Z down to `z`, as on a mill whose work zero is the top of the stock.
    pub fn with_z_below(mut self, z: f64) -> Self {
        self.min.z = z;
        self
    }
}

impl Default for Envelope {
    /// An envelope that allows any position.
    fn default() -> Self {
        let far = Point {
            x: f64::MAX,
            y: f64::MAX,
            z: f64::MAX,
        };
        Envelope {
            min: Point {
                x: -far.x,
                y: -far.y,
                z: -far.z,
            },
            max: far,
        }
    }
}

/// What a preparer and the agent need to know about the target machine.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineProfile {
    /// Where the machine may move.
    pub envelope: Envelope,
    /// Highest feed rate, in millimetres per minute as G-code uses.
    pub max_feed_rate: Option<f64>,
    /// Highest spindle speed in revolutions per minute, for CNC machines.
    pub max_spindle_speed: Option<f64>,
    /// The `S` value that means full power, for lasers (GRBL's `$30`).
    pub laser_max_s: Option<f64>,
    /// Highest fraction of full laser power any program may command.
    pub max_power_fraction: Option<f64>,
    /// Highest nozzle temperature, for FDM printers.
    pub max_nozzle_temperature: Option<f64>,
    /// Highest bed temperature, for FDM printers.
    pub max_bed_temperature: Option<f64>,
}

/// A limit a program would exceed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Violation {
    /// Motion leaves the envelope on one axis.
    OutsideWorkArea {
        /// The axis, `x`, `y` or `z`.
        axis: char,
        /// The furthest commanded coordinate.
        reached: f64,
        /// Lowest allowed coordinate.
        min: f64,
        /// Highest allowed coordinate.
        max: f64,
    },
    /// A feed rate above the limit, in millimetres per minute.
    FeedRate {
        /// Commanded feed rate.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
    },
    /// A spindle speed above the limit.
    SpindleSpeed {
        /// Commanded speed.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
        /// The line that commands it.
        line: usize,
    },
    /// Laser power above the allowed fraction.
    LaserPower {
        /// Commanded fraction of full power.
        requested: f64,
        /// Allowed fraction.
        limit: f64,
        /// The line that commands it.
        line: usize,
    },
    /// A nozzle temperature above the limit.
    NozzleTemperature {
        /// Commanded temperature.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
    },
    /// A bed temperature above the limit.
    BedTemperature {
        /// Commanded temperature.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
    },
}

impl MachineProfile {
    /// Returns every limit the analyzed program would exceed.
    pub fn check(&self, a: &Analysis) -> Vec<Violation> {
        let mut out = Vec::new();
        if let Some(b) = a.bounds {
            let axes = [
                (
                    'x',
                    b.min.x,
                    b.max.x,
                    self.envelope.min.x,
                    self.envelope.max.x,
                ),
                (
                    'y',
                    b.min.y,
                    b.max.y,
                    self.envelope.min.y,
                    self.envelope.max.y,
                ),
                (
                    'z',
                    b.min.z,
                    b.max.z,
                    self.envelope.min.z,
                    self.envelope.max.z,
                ),
            ];
            for (axis, low, high, min, max) in axes {
                let reached = if high > max + EPSILON {
                    Some(high)
                } else if low < min - EPSILON {
                    Some(low)
                } else {
                    None
                };
                if let Some(reached) = reached {
                    out.push(Violation::OutsideWorkArea {
                        axis,
                        reached,
                        min,
                        max,
                    });
                }
            }
        }
        if let (Some(limit), Some(requested)) = (self.max_feed_rate, a.max_feed_rate)
            && requested > limit + EPSILON
        {
            out.push(Violation::FeedRate { requested, limit });
        }
        if let Some(peak) = a.max_spindle {
            if let (Some(full), Some(limit)) = (self.laser_max_s, self.max_power_fraction) {
                let requested = peak.value / full;
                if requested > limit + EPSILON {
                    out.push(Violation::LaserPower {
                        requested,
                        limit,
                        line: peak.line,
                    });
                }
            }
            if let Some(limit) = self.max_spindle_speed
                && peak.value > limit + EPSILON
            {
                out.push(Violation::SpindleSpeed {
                    requested: peak.value,
                    limit,
                    line: peak.line,
                });
            }
        }
        if let (Some(limit), Some(requested)) = (self.max_nozzle_temperature, a.temperatures.nozzle)
            && requested > limit
        {
            out.push(Violation::NozzleTemperature { requested, limit });
        }
        if let (Some(limit), Some(requested)) = (self.max_bed_temperature, a.temperatures.bed)
            && requested > limit
        {
            out.push(Violation::BedTemperature { requested, limit });
        }
        out
    }
}

const EPSILON: f64 = 1e-6;

impl Violation {
    /// A sentence for an operator.
    pub fn describe(&self) -> String {
        match *self {
            Violation::OutsideWorkArea {
                axis,
                reached,
                min,
                max,
            } => format!(
                "Motion reaches {} {} mm; the work area is {} to {} mm.",
                axis.to_ascii_uppercase(),
                num(reached),
                num(min),
                num(max)
            ),
            Violation::FeedRate { requested, limit } => format!(
                "The feed rate reaches {} mm/min; the limit is {}.",
                num(requested),
                num(limit)
            ),
            Violation::SpindleSpeed {
                requested,
                limit,
                line,
            } => format!(
                "Line {line} commands {} rpm; the limit is {}.",
                num(requested),
                num(limit)
            ),
            Violation::LaserPower {
                requested,
                limit,
                line,
            } => format!(
                "Line {line} commands {}% laser power; the limit is {}%.",
                num(requested * 100.0),
                num(limit * 100.0)
            ),
            Violation::NozzleTemperature { requested, limit } => format!(
                "The nozzle is set to {} °C; the limit is {} °C.",
                num(requested),
                num(limit)
            ),
            Violation::BedTemperature { requested, limit } => format!(
                "The bed is set to {} °C; the limit is {} °C.",
                num(requested),
                num(limit)
            ),
        }
    }

    /// All violations as one message.
    pub fn describe_all(violations: &[Violation]) -> String {
        violations
            .iter()
            .map(Violation::describe)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Formats a number without a trailing `.0` and with at most two decimals.
fn num(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}
