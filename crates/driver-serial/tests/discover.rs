//! Finding which firmware answers on a serial line, without moving anything.

use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use terramold_driver_serial::Port;
use terramold_driver_serial::discover::{FirmwareKind, probe};

/// A serial line that answers each write with scripted lines.
struct Scripted {
    pending: VecDeque<String>,
    replies: Vec<(&'static [u8], Vec<&'static str>)>,
    written: Vec<Vec<u8>>,
}

impl Scripted {
    fn new(banner: &[&str], replies: Vec<(&'static [u8], Vec<&'static str>)>) -> Self {
        Self {
            pending: banner.iter().map(|s| (*s).to_owned()).collect(),
            replies,
            written: Vec::new(),
        }
    }
}

impl Port for Scripted {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written.push(bytes.to_vec());
        if let Some((_, lines)) = self.replies.iter().find(|(w, _)| *w == bytes) {
            self.pending.extend(lines.iter().map(|s| (*s).to_owned()));
        }
        Ok(())
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        Ok(self.pending.pop_front())
    }
}

const WAIT: Duration = Duration::from_millis(200);

#[test]
fn a_grbl_controller_is_recognised_by_its_banner_and_status() {
    let mut port = Scripted::new(
        &["Grbl 1.1h ['$' for help]"],
        vec![(
            b"?",
            vec!["<Idle|MPos:0.000,0.000,0.000|FS:0,0|WCO:0.000,0.000,0.000>"],
        )],
    );
    let found = probe(&mut port, WAIT).unwrap().unwrap();
    assert_eq!(found.firmware, FirmwareKind::Grbl);
    assert_eq!(found.version, "1.1h");
    assert_eq!(found.state.as_deref(), Some("Idle"));
}

#[test]
fn a_grbl_controller_that_did_not_reset_still_answers_its_status() {
    let mut port = Scripted::new(
        &[],
        vec![
            (b"M115\n", vec!["error:20"]),
            (b"?", vec!["<Alarm|MPos:0.000,0.000,0.000|FS:0,0>"]),
        ],
    );
    let found = probe(&mut port, WAIT).unwrap().unwrap();
    assert_eq!(found.firmware, FirmwareKind::Grbl);
    assert_eq!(found.state.as_deref(), Some("Alarm"));
}

#[test]
fn a_marlin_printer_is_recognised_by_its_firmware_report() {
    let mut port = Scripted::new(
        &["start"],
        vec![(
            b"M115\n",
            vec![
                "FIRMWARE_NAME:Marlin 2.1.2.1 (Sep  1 2023 12:00:00) SOURCE_CODE_URL:github.com/MarlinFirmware/Marlin",
                "ok",
            ],
        )],
    );
    let found = probe(&mut port, WAIT).unwrap().unwrap();
    assert_eq!(found.firmware, FirmwareKind::Marlin);
    assert_eq!(found.version, "2.1.2.1");
}

#[test]
fn a_silent_line_is_not_a_machine() {
    let mut port = Scripted::new(&[], Vec::new());
    assert!(probe(&mut port, WAIT).unwrap().is_none());
}

#[test]
fn probing_only_asks_questions() {
    let mut port = Scripted::new(
        &["Grbl 1.1h ['$' for help]"],
        vec![(b"?", vec!["<Idle|MPos:0,0,0>"])],
    );
    probe(&mut port, WAIT).unwrap();
    let mut silent = Scripted::new(&[], Vec::new());
    probe(&mut silent, WAIT).unwrap();
    for written in port.written.iter().chain(&silent.written) {
        assert!(
            [b"?".as_slice(), b"M115\n".as_slice()].contains(&written.as_slice()),
            "probe wrote {:?}",
            String::from_utf8_lossy(written)
        );
    }
}

#[test]
fn only_usb_serial_devices_are_candidates() {
    use terramold_driver_serial::discover::is_candidate;
    for name in [
        "/dev/cu.usbserial-1420",
        "/dev/cu.wchusbserial1420",
        "/dev/cu.usbmodem14101",
        "/dev/cu.SLAB_USBtoUART",
        "/dev/ttyUSB0",
        "/dev/ttyACM0",
        "COM3",
    ] {
        assert!(is_candidate(name), "{name} should be probed");
    }
    for name in [
        "/dev/cu.BLTH",
        "/dev/cu.Bluetooth-Incoming-Port",
        "/dev/tty.usbserial-1420",
        "/dev/ttyS0",
    ] {
        assert!(!is_candidate(name), "{name} should be skipped");
    }
}
