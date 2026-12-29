//! The ChiTu Wi-Fi driver against an in-memory board.

use std::collections::BTreeMap;

use terramold_driver::{
    AttemptState, Driver, DriverError, Execution, Operation, StagedInput, StartConfirmation,
    StartOutcome,
};
use terramold_driver_chitu::{
    ChituConfig, ChituDriver, ChituLink, LinkError, attempt_file, packet,
};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

/// A ChiTu board that keeps its files in memory.
#[derive(Default)]
struct FakeBoard {
    files: BTreeMap<String, Vec<u8>>,
    open: Option<(String, Vec<u8>)>,
    printing: Option<String>,
    position: u64,
    paused: bool,
    commands: Vec<String>,
    reachable: bool,
    /// Offsets whose chunk the board asks to have sent again once.
    resend_once: Vec<u32>,
}

impl FakeBoard {
    fn new() -> Self {
        Self {
            reachable: true,
            ..Self::default()
        }
    }

    fn size(&self) -> u64 {
        self.printing
            .as_ref()
            .and_then(|f| self.files.get(f))
            .map_or(0, |b| b.len() as u64)
    }

    fn end(&mut self) {
        self.printing = None;
        self.position = 0;
        self.paused = false;
    }
}

impl ChituLink for FakeBoard {
    fn command(&mut self, line: &str) -> Result<String, LinkError> {
        if !self.reachable {
            return Err(LinkError::NotDelivered("no route".into()));
        }
        self.commands.push(line.to_owned());
        let quoted = |l: &str| l.split('\'').nth(1).map(str::to_owned);
        let answer = match line.split(' ').next().unwrap_or_default() {
            "M4000" => format!(
                "ok B:0/0 E1:0/0 E2:0/0 X:0.000 Y:0.000 Z:5.000 F:0/0 D:{}/{}/{} T:12",
                self.position,
                self.size(),
                u8::from(self.paused)
            ),
            "M4006" => match &self.printing {
                Some(file) => format!("ok '{file}'"),
                None => "ok ''".into(),
            },
            "M22" => "ok N:0".into(),
            "M28" => {
                let name = line.trim_start_matches("M28 ").to_owned();
                self.open = Some((name, Vec::new()));
                "ok N:0".into()
            }
            "M29" => {
                let (name, bytes) = self.open.take().unwrap();
                self.files.insert(name, bytes);
                "Done saving file!\r\nok N:0".into()
            }
            "M20" => {
                let mut list = String::from("Begin file list\r\n");
                for (name, bytes) in &self.files {
                    list.push_str(&format!("{name} {}\r\n", bytes.len()));
                }
                list.push_str(&format!("End file list\r\nok L:{}", self.files.len()));
                list
            }
            "M6030" => {
                let file = quoted(line).unwrap();
                if self.files.contains_key(&file) && self.printing.is_none() {
                    self.printing = Some(file);
                    "ok N:0".into()
                } else {
                    "Error:Cann't open file".into()
                }
            }
            "M25" => {
                self.paused = true;
                "ok N:0".into()
            }
            "M24" => {
                self.paused = false;
                "ok N:0".into()
            }
            "M33" => {
                self.end();
                "ok N:0".into()
            }
            _ => "ok".into(),
        };
        Ok(answer)
    }

    fn write(&mut self, packet: &[u8]) -> Result<String, LinkError> {
        if !self.reachable {
            return Err(LinkError::NotDelivered("no route".into()));
        }
        let n = packet.len();
        assert_eq!(packet[n - 1], 0x83);
        let check = packet[..n - 2].iter().fold(0u8, |a, b| a ^ b);
        assert_eq!(packet[n - 2], check, "XOR check byte");
        let offset = u32::from_le_bytes(packet[n - 6..n - 2].try_into().unwrap());
        if let Some(i) = self.resend_once.iter().position(|o| *o == offset) {
            self.resend_once.remove(i);
            return Ok(format!("resend {offset}"));
        }
        let (_, bytes) = self.open.as_mut().unwrap();
        assert_eq!(bytes.len() as u32, offset, "chunks arrive in order");
        bytes.extend_from_slice(&packet[..n - 6]);
        Ok("ok".into())
    }
}

fn layers(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i % 251) as u8).collect()
}

fn input(bytes: Vec<u8>) -> StagedInput {
    StagedInput {
        name: "slices".into(),
        digest: digest::sha256(&bytes),
        bytes,
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/photon".into(),
        job: "mini".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "mini",
        "photon",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn config() -> ChituConfig {
    ChituConfig {
        extension: "ctb".into(),
    }
}

fn staged(bytes: Vec<u8>) -> ChituDriver<FakeBoard> {
    let mut driver = ChituDriver::new(FakeBoard::new(), config());
    driver.stage(&input(bytes)).unwrap();
    driver
}

#[test]
fn describes_a_controlled_resin_printer() {
    let d = ChituDriver::new(FakeBoard::new(), config()).describe();
    assert_eq!(d.driver_type, "chitu-wifi");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.execution, Execution::Onboard);
    assert_eq!(d.start_confirmation, StartConfirmation::Confirmed);
    assert!(d.operations.contains(&Operation::Cancel));
}

#[test]
fn a_packet_carries_its_offset_a_check_byte_and_the_end_mark() {
    let p = packet(b"abc", 0x1234_5678);
    assert_eq!(&p[..3], b"abc");
    assert_eq!(&p[3..7], &[0x78, 0x56, 0x34, 0x12]);
    assert_eq!(p[7], p[..7].iter().fold(0, |a, b| a ^ b));
    assert_eq!(p[8], 0x83);
}

#[test]
fn a_start_uploads_in_chunks_and_prints_the_attempt_file() {
    let bytes = layers(5000);
    let mut driver = staged(bytes.clone());
    driver.transport_mut().resend_once.push(1280);
    assert_eq!(
        driver.start(&permit("a/1"), "slices"),
        StartOutcome::Accepted
    );
    let file = attempt_file(&AttemptId::from("a/1"), "ctb");
    assert_eq!(file, "tm-a~2F1.ctb");
    let board = driver.transport();
    assert_eq!(board.files.get(&file), Some(&bytes));
    assert!(board.commands.contains(&format!("M6030 '{file}'")));

    driver.transport_mut().position = 2500;
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("a/1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.5).abs() < 1e-9);
}

#[test]
fn staging_checks_the_digest_and_leaves_the_slices_to_the_printer() {
    let mut driver = ChituDriver::new(FakeBoard::new(), config());
    assert!(driver.stage(&input(b"G28\nG1 X10\n".to_vec())).is_ok());
    let mut wrong = input(layers(10));
    wrong.digest = digest::sha256(b"else");
    assert_eq!(driver.stage(&wrong), Err(DriverError::DigestMismatch));
}

#[test]
fn a_second_start_prints_nothing_more_even_after_a_restart() {
    let mut driver = staged(layers(100));
    driver.start(&permit("a1"), "slices");
    assert_eq!(
        driver.start(&permit("a1"), "slices"),
        StartOutcome::Accepted
    );
    let board = std::mem::take(driver.transport_mut());
    let mut again = ChituDriver::new(board, config());
    again.stage(&input(layers(100))).unwrap();
    assert_eq!(again.start(&permit("a1"), "slices"), StartOutcome::Accepted);
    let starts = again
        .transport()
        .commands
        .iter()
        .filter(|c| c.starts_with("M6030"))
        .count();
    assert_eq!(starts, 1);
}

#[test]
fn a_busy_printer_rejects_another_attempt() {
    let mut board = FakeBoard::new();
    board.files.insert("other.ctb".into(), layers(10));
    board.printing = Some("other.ctb".into());
    let mut driver = ChituDriver::new(board, config());
    driver.stage(&input(layers(10))).unwrap();
    assert_eq!(
        driver.start(&permit("a1"), "slices"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert!(driver.observe().unwrap().attempt.is_none());
}

#[test]
fn a_print_that_runs_to_its_end_succeeded() {
    let mut driver = staged(layers(100));
    driver.start(&permit("a1"), "slices");
    driver.transport_mut().position = 100;
    driver.observe().unwrap();
    driver.transport_mut().end();
    let seen = driver.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Succeeded);
}

#[test]
fn a_print_stopped_at_the_printer_failed() {
    let mut driver = staged(layers(100));
    driver.start(&permit("a1"), "slices");
    driver.transport_mut().position = 30;
    driver.observe().unwrap();
    driver.transport_mut().end();
    assert!(matches!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Failed { .. }
    ));
}

#[test]
fn pause_resume_and_cancel_drive_the_attempt() {
    let mut driver = staged(layers(100));
    driver.start(&permit("a1"), "slices");
    let id = AttemptId::from("a1");
    driver.pause(&id).unwrap();
    assert_eq!(driver.observe().unwrap().phase, MachinePhase::Paused);
    driver.resume(&id).unwrap();
    driver.cancel(&id).unwrap();
    assert!(driver.transport().commands.contains(&"M33 I5".to_owned()));
    assert_eq!(
        driver.observe().unwrap().attempt.unwrap().state,
        AttemptState::Cancelled
    );
    assert_eq!(
        driver.pause(&AttemptId::from("b")),
        Err(DriverError::Refused("NotCurrentAttempt".into()))
    );
}

#[test]
fn an_unreachable_board_is_reported() {
    let mut board = FakeBoard::new();
    board.reachable = false;
    let mut driver = ChituDriver::new(board, config());
    assert_eq!(driver.observe(), Err(DriverError::Unreachable));
}
