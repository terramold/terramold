//! Fake firmwares on a fake serial line.

#![allow(dead_code)]

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use terramold_driver_serial::Port;
use terramold_driver_serial::protocol::marlin;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Marlin,
    Grbl,
}

/// How the firmware answers one program line.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    /// Keeps the answer until `release`; Marlin reports `busy` meanwhile.
    Hold,
    /// Never answers.
    Drop,
    /// Answers with this line instead of `ok`.
    Fail(String),
    /// Marlin: reports a checksum error once and asks for the line again.
    Corrupt,
}

#[derive(Debug)]
struct State {
    kind: Kind,
    /// Every line and real-time byte the driver wrote, in order.
    received: Vec<String>,
    outbox: VecDeque<String>,
    answers: Vec<(usize, Answer)>,
    held: bool,
    last_busy: Instant,
    unplugged: bool,
    mute: bool,
    alarm: bool,
    expected: u64,
    program: usize,
}

/// The test's side of a fake firmware.
#[derive(Debug, Clone)]
pub struct Firmware(Arc<Mutex<State>>);

/// The driver's side: the serial line.
#[derive(Debug)]
pub struct FakePort(Arc<Mutex<State>>);

impl Firmware {
    pub fn new(kind: Kind) -> (Self, FakePort) {
        let state = Arc::new(Mutex::new(State {
            kind,
            received: Vec::new(),
            outbox: VecDeque::new(),
            answers: Vec::new(),
            held: false,
            last_busy: Instant::now(),
            unplugged: false,
            mute: false,
            alarm: false,
            expected: 1,
            program: 0,
        }));
        let banner = match kind {
            Kind::Marlin => "start",
            Kind::Grbl => "Grbl 1.1h ['$' for help]",
        };
        state.lock().unwrap().outbox.push_back(banner.into());
        (Self(state.clone()), FakePort(state))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    /// Keeps the answer to program line `n` (from 1) until `release`.
    pub fn hold(&self, n: usize) {
        self.state().answers.push((n, Answer::Hold));
    }

    /// Never answers program line `n`.
    pub fn drop_reply(&self, n: usize) {
        self.state().answers.push((n, Answer::Drop));
    }

    /// Answers program line `n` with `line`.
    pub fn fail(&self, n: usize, line: &str) {
        self.state().answers.push((n, Answer::Fail(line.into())));
    }

    /// Reports a checksum error for program line `n` once.
    pub fn corrupt(&self, n: usize) {
        self.state().answers.push((n, Answer::Corrupt));
    }

    pub fn release(&self) {
        let mut state = self.state();
        if state.held {
            state.held = false;
            state.outbox.push_back("ok".into());
        }
    }

    pub fn unplug(&self) {
        self.state().unplugged = true;
    }

    /// Plugs the line back in; the firmware restarts.
    pub fn replug(&self) {
        let mut state = self.state();
        state.unplugged = false;
        state.held = false;
        state.outbox.clear();
        state.outbox.push_back("start".into());
    }

    /// Stops or resumes answering anything.
    pub fn mute(&self, mute: bool) {
        self.state().mute = mute;
    }

    pub fn alarm(&self, alarm: bool) {
        self.state().alarm = alarm;
    }

    /// Writes a line to the driver without being asked.
    pub fn say(&self, line: &str) {
        self.state().outbox.push_back(line.into());
    }

    pub fn received(&self) -> Vec<String> {
        self.state().received.clone()
    }

    /// The program lines received, without line numbers and checksums.
    pub fn program(&self) -> Vec<String> {
        let kind = self.state().kind;
        self.received()
            .into_iter()
            .filter_map(|line| match kind {
                Kind::Marlin => line
                    .strip_prefix('N')
                    .and_then(|l| l.split_once(' '))
                    .map(|(_, rest)| rest.rsplit_once('*').map_or(rest, |(c, _)| c).to_owned()),
                Kind::Grbl => {
                    (!matches!(line.as_str(), "?" | "!" | "~" | "<reset>")).then_some(line)
                }
            })
            .collect()
    }
}

impl State {
    fn answer_program_line(&mut self) {
        self.program += 1;
        let n = self.program;
        let answer = self
            .answers
            .iter()
            .position(|(line, _)| *line == n)
            .map(|i| self.answers.remove(i).1);
        match answer {
            None => self.outbox.push_back("ok".into()),
            Some(Answer::Hold) => {
                self.held = true;
                self.last_busy = Instant::now();
            }
            Some(Answer::Drop) => {}
            Some(Answer::Fail(line)) => self.outbox.push_back(line),
            Some(Answer::Corrupt) => unreachable!(),
        }
    }

    fn marlin(&mut self, line: &str) {
        if line == "M110 N0" {
            self.expected = 1;
            self.outbox.push_back("ok".into());
            return;
        }
        if line == "M105" {
            self.outbox.push_back("ok T:20.0 /0.0 B:20.0 /0.0".into());
            return;
        }
        let Some(numbered) = line.strip_prefix('N') else {
            self.outbox.push_back("ok".into());
            return;
        };
        let (body, checksum) = line.rsplit_once('*').expect("a checksum");
        let number: u64 = numbered.split(' ').next().unwrap().parse().unwrap();
        let corrupt = self
            .answers
            .iter()
            .position(|(n, a)| *n == self.program + 1 && *a == Answer::Corrupt);
        if let Some(i) = corrupt {
            self.answers.remove(i);
            self.resend("Error:checksum mismatch");
            return;
        }
        if checksum.parse::<u8>().ok() != Some(marlin::checksum(body)) {
            self.resend("Error:checksum mismatch");
            return;
        }
        if number != self.expected {
            self.resend("Error:Line Number is not Last Line Number+1");
            return;
        }
        self.expected += 1;
        self.answer_program_line();
    }

    fn resend(&mut self, error: &str) {
        let last = self.expected - 1;
        self.outbox.push_back(format!("{error}, Last Line: {last}"));
        self.outbox.push_back(format!("Resend: {}", self.expected));
        self.outbox.push_back("ok".into());
    }

    fn grbl(&mut self, line: &str) {
        match line {
            "?" => {
                let state = if self.alarm {
                    "Alarm"
                } else if self.held {
                    "Run"
                } else {
                    "Idle"
                };
                self.outbox
                    .push_back(format!("<{state}|MPos:0.000,0.000,0.000|FS:0,0>"));
            }
            "!" | "~" => {}
            "<reset>" => {
                self.held = false;
                self.outbox.clear();
                self.outbox.push_back("Grbl 1.1h ['$' for help]".into());
            }
            _ if self.alarm => self.outbox.push_back("error:9".into()),
            _ => self.answer_program_line(),
        }
    }
}

impl Port for FakePort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.unplugged {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        let text = if bytes == [0x18] {
            "<reset>".to_owned()
        } else {
            String::from_utf8_lossy(bytes)
                .trim_end_matches('\n')
                .to_owned()
        };
        state.received.push(text.clone());
        if state.mute {
            return Ok(());
        }
        match state.kind {
            Kind::Marlin => state.marlin(&text),
            Kind::Grbl => state.grbl(&text),
        }
        Ok(())
    }

    fn read_line(&mut self) -> io::Result<Option<String>> {
        {
            let mut state = self.0.lock().unwrap();
            if state.unplugged {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
            }
            if state.mute {
                state.outbox.clear();
            }
            if state.kind == Kind::Marlin
                && state.held
                && state.last_busy.elapsed() > Duration::from_millis(50)
            {
                state.last_busy = Instant::now();
                state.outbox.push_back("echo:busy: processing".into());
            }
            if let Some(line) = state.outbox.pop_front() {
                return Ok(Some(line));
            }
        }
        thread::sleep(Duration::from_millis(1));
        Ok(None)
    }
}

/// Waits until `condition` holds, for up to three seconds.
pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        thread::sleep(Duration::from_millis(5));
    }
}
