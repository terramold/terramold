//! Checks of the FDM profile.
//!
//! The agent scans G-code for heater commands and rejects inputs that would
//! exceed the machine's safety limits (ADR 0004).

use serde::{Deserialize, Serialize};

/// Safety limits of an FDM machine, in degrees Celsius.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FdmLimits {
    /// Highest allowed nozzle temperature.
    pub max_nozzle_temperature: f64,
    /// Highest allowed bed temperature.
    pub max_bed_temperature: f64,
}

/// The highest temperatures an input commands.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TemperaturePeaks {
    /// Highest nozzle target, if any.
    pub nozzle: Option<f64>,
    /// Highest bed target, if any.
    pub bed: Option<f64>,
}

/// A limit an input would exceed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LimitViolation {
    /// The nozzle would exceed its limit.
    NozzleTemperature {
        /// Commanded temperature.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
    },
    /// The bed would exceed its limit.
    BedTemperature {
        /// Commanded temperature.
        requested: f64,
        /// Allowed maximum.
        limit: f64,
    },
}

impl FdmLimits {
    /// Checks the peaks of an input against the limits.
    pub fn check(&self, peaks: &TemperaturePeaks) -> Result<(), Vec<LimitViolation>> {
        let mut violations = Vec::new();
        if let Some(t) = peaks.nozzle.filter(|t| *t > self.max_nozzle_temperature) {
            violations.push(LimitViolation::NozzleTemperature {
                requested: t,
                limit: self.max_nozzle_temperature,
            });
        }
        if let Some(t) = peaks.bed.filter(|t| *t > self.max_bed_temperature) {
            violations.push(LimitViolation::BedTemperature {
                requested: t,
                limit: self.max_bed_temperature,
            });
        }
        if violations.is_empty() {
            Ok(())
        } else {
            Err(violations)
        }
    }
}

#[derive(Clone, Copy)]
enum Heater {
    Nozzle,
    Bed,
}

/// Finds the highest nozzle and bed temperatures commanded by G-code.
///
/// Recognizes `M104`, `M109`, `M140` and `M190` with an `S` parameter, and
/// Klipper's `SET_HEATER_TEMPERATURE`. Comments after `;` are ignored.
pub fn scan_gcode(gcode: &str) -> TemperaturePeaks {
    let mut peaks = TemperaturePeaks::default();
    for line in gcode.lines() {
        let code = line.split(';').next().unwrap_or("").trim();
        let Some((heater, target)) = parse_heater_command(code) else {
            continue;
        };
        let slot = match heater {
            Heater::Nozzle => &mut peaks.nozzle,
            Heater::Bed => &mut peaks.bed,
        };
        *slot = Some(slot.map_or(target, |current| current.max(target)));
    }
    peaks
}

fn parse_heater_command(code: &str) -> Option<(Heater, f64)> {
    let mut words = code.split_whitespace();
    let command = words.next()?.to_ascii_uppercase();
    match command.as_str() {
        "M104" | "M109" | "M140" | "M190" => {
            let heater = if command == "M140" || command == "M190" {
                Heater::Bed
            } else {
                Heater::Nozzle
            };
            let target = words
                .find_map(|w| w.strip_prefix(['S', 's']))?
                .parse()
                .ok()?;
            Some((heater, target))
        }
        "SET_HEATER_TEMPERATURE" => {
            let mut heater = None;
            let mut target = None;
            for word in words {
                let (key, value) = word.split_once('=')?;
                match key.to_ascii_uppercase().as_str() {
                    "HEATER" if value == "heater_bed" => heater = Some(Heater::Bed),
                    "HEATER" if value.starts_with("extruder") => heater = Some(Heater::Nozzle),
                    "TARGET" => target = value.parse().ok(),
                    _ => {}
                }
            }
            Some((heater?, target?))
        }
        _ => None,
    }
}
