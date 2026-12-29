//! Finding which firmware answers on a serial line.
//!
//! [`probe`] only asks questions: GRBL's real-time status request `?` and
//! Marlin's firmware report `M115`. Neither moves the machine, heats it or
//! changes a setting, so a machine can be probed while a person stands at
//! it. Opening the line may reset boards that reset on connection, as many
//! GRBL controllers do; that stops nothing, because a machine being probed
//! is not running a program from this agent.

use std::io;
use std::time::{Duration, Instant};

use crate::Port;

/// A firmware family the serial drivers speak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirmwareKind {
    /// GRBL and compatible controllers, for CNC machines and lasers.
    Grbl,
    /// Marlin and other RepRap firmwares, for printers.
    Marlin,
}

/// A firmware that answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// Its family.
    pub firmware: FirmwareKind,
    /// Its version, or `unknown`.
    pub version: String,
    /// Its state, such as `Idle` or `Alarm`, when it reports one.
    pub state: Option<String>,
}

/// Asks the firmware on `port` what it is, waiting up to `wait` for each
/// answer. Returns `None` when nothing recognisable answers.
pub fn probe(port: &mut dyn Port, wait: Duration) -> io::Result<Option<Found>> {
    let mut grbl_version = None;
    for line in read_for(port, wait, |l| l.starts_with("Grbl "))? {
        if let Some(version) = grbl_banner(&line) {
            grbl_version = Some(version);
        }
    }
    if let Some(version) = grbl_version {
        return grbl_status(port, wait, version).map(Some);
    }

    port.write(b"M115\n")?;
    let mut grbl_error = false;
    for line in read_for(port, wait, |l| {
        l.contains("FIRMWARE_NAME:") || l.starts_with("error:")
    })? {
        if let Some(version) = marlin_version(&line) {
            return Ok(Some(Found {
                firmware: FirmwareKind::Marlin,
                version,
                state: None,
            }));
        }
        if let Some(version) = grbl_banner(&line) {
            return grbl_status(port, wait, version).map(Some);
        }
        grbl_error |= line.starts_with("error:");
    }
    if grbl_error {
        return grbl_status(port, wait, "unknown".to_owned()).map(Some);
    }
    Ok(None)
}

fn grbl_status(port: &mut dyn Port, wait: Duration, version: String) -> io::Result<Found> {
    port.write(b"?")?;
    let state = read_for(port, wait, |l| l.starts_with('<'))?
        .iter()
        .find_map(|l| status_state(l));
    Ok(Found {
        firmware: FirmwareKind::Grbl,
        version,
        state,
    })
}

/// Reads lines until one satisfies `done` or `wait` passes, and returns them.
fn read_for(
    port: &mut dyn Port,
    wait: Duration,
    done: impl Fn(&str) -> bool,
) -> io::Result<Vec<String>> {
    let deadline = Instant::now() + wait;
    let mut lines = Vec::new();
    while Instant::now() < deadline {
        match port.read_line()? {
            Some(line) => {
                let finished = done(&line);
                lines.push(line);
                if finished {
                    break;
                }
            }
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    Ok(lines)
}

fn grbl_banner(line: &str) -> Option<String> {
    let rest = line.strip_prefix("Grbl ")?;
    Some(
        rest.split_whitespace()
            .next()
            .unwrap_or("unknown")
            .to_owned(),
    )
}

fn marlin_version(line: &str) -> Option<String> {
    let rest = &line[line.find("FIRMWARE_NAME:")? + "FIRMWARE_NAME:".len()..];
    let name_and_version = rest.split(" (").next().unwrap_or(rest);
    let name_and_version = name_and_version
        .split(" SOURCE_CODE_URL:")
        .next()
        .unwrap_or(name_and_version);
    let version = name_and_version
        .split_whitespace()
        .nth(1)
        .unwrap_or("unknown");
    Some(version.to_owned())
}

fn status_state(line: &str) -> Option<String> {
    let body = line.strip_prefix('<')?;
    let state = body.split(['|', '>', ',']).next()?;
    let state = state.split(':').next().unwrap_or(state);
    (!state.is_empty()).then(|| state.to_owned())
}

/// Whether a serial device name looks like a USB serial adapter that may
/// lead to a machine: not Bluetooth, not a built-in serial port and, on
/// macOS, the `cu.` device rather than its `tty.` twin.
pub fn is_candidate(name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower.starts_with("com") {
        return true;
    }
    if lower.starts_with("/dev/tty.") {
        return false;
    }
    ["usb", "acm", "wch", "slab"]
        .iter()
        .any(|k| lower.contains(k))
}

/// Serial devices that may be machines, in name order.
#[cfg(feature = "system-ports")]
pub fn candidates() -> Vec<String> {
    let mut ports: Vec<String> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.port_name)
        .filter(|name| is_candidate(name))
        .collect();
    ports.sort();
    ports
}
