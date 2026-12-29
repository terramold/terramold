//! Lists the serial devices that answer like a machine firmware.
//!
//! Run with `cargo run -p terramold-driver-serial --example discover`, and
//! optionally a baud rate (default 115200). It only asks questions: nothing
//! moves, heats or changes a setting.

use std::time::Duration;

use terramold_driver_serial::discover::{candidates, probe};
use terramold_driver_serial::open;

fn main() {
    let baud: u32 = std::env::args()
        .nth(1)
        .and_then(|b| b.parse().ok())
        .unwrap_or(115_200);
    let ports = candidates();
    if ports.is_empty() {
        println!("No serial devices found.");
    }
    for path in ports {
        match open(&path, baud).map(|mut port| probe(&mut port, Duration::from_secs(3))) {
            Ok(Ok(Some(found))) => println!(
                "{path}: {:?} {} ({})",
                found.firmware,
                found.version,
                found.state.as_deref().unwrap_or("no state reported")
            ),
            Ok(Ok(None)) => println!("{path}: no machine answered"),
            Ok(Err(e)) | Err(e) => println!("{path}: {e}"),
        }
    }
}
