//! The sender: a thread that owns the serial line, feeds the attempt's lines
//! one at a time and keeps the link checked while nothing runs.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use terramold_driver::StartOutcome;
use terramold_model::AttemptId;

use crate::LinkConfig;
use crate::port::Port;
use crate::protocol::{Reply, grbl, marlin};

/// How often one line is sent again before the link is given up.
const MAX_RESENDS: usize = 5;

/// What Marlin is sent to stop an attempt: a quick stop, then heaters, fan
/// and motors off.
const MARLIN_STOP: [&str; 5] = ["M410", "M104 S0", "M140 S0", "M107", "M84"];

/// GRBL's real-time soft reset: it stops motion and the spindle at once.
const GRBL_RESET: &[u8] = &[0x18];

/// The firmware on the other end of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Firmware {
    Marlin,
    Grbl,
}

impl Firmware {
    pub(crate) fn clean(self, line: &str) -> Option<String> {
        match self {
            Self::Marlin => marlin::clean(line),
            Self::Grbl => grbl::clean(line),
        }
    }

    fn parse(self, line: &str) -> Reply {
        match self {
            Self::Marlin => marlin::parse(line),
            Self::Grbl => grbl::parse(line),
        }
    }

    fn frame(self, number: u64, command: &str) -> Vec<u8> {
        match self {
            Self::Marlin => marlin::frame(number, command).into_bytes(),
            Self::Grbl => format!("{command}\n").into_bytes(),
        }
    }

    /// Sent before the first line of an attempt.
    fn prepare(self) -> Option<&'static str> {
        match self {
            Self::Marlin => Some("M110 N0"),
            Self::Grbl => None,
        }
    }

    /// Appended to every attempt: it is answered only once every move has
    /// finished, so the last answer means the attempt is done.
    pub(crate) fn final_line(self) -> &'static str {
        match self {
            Self::Marlin => "M400",
            Self::Grbl => "G4 P0.01",
        }
    }

    fn heartbeat(self) -> &'static [u8] {
        match self {
            Self::Marlin => b"M105\n",
            Self::Grbl => b"?",
        }
    }

    fn answers_heartbeat(self, line: &str) -> bool {
        match self {
            Self::Marlin => marlin::parse(line) == Reply::Ok,
            Self::Grbl => line.starts_with('<'),
        }
    }

    fn pause_now(self) -> Option<&'static [u8]> {
        (self == Self::Grbl).then_some(b"!")
    }

    fn resume_now(self) -> Option<&'static [u8]> {
        (self == Self::Grbl).then_some(b"~")
    }

    fn reset(self) -> Option<&'static [u8]> {
        (self == Self::Grbl).then_some(GRBL_RESET)
    }

    fn stop_lines(self) -> &'static [&'static str] {
        match self {
            Self::Marlin => &MARLIN_STOP,
            Self::Grbl => &[],
        }
    }

    /// Whether a fault leaves the machine stopped until someone sees to it.
    fn halts(self, fault: &str) -> bool {
        match self {
            Self::Marlin => true,
            Self::Grbl => fault.starts_with("ALARM"),
        }
    }
}

/// What the driver and the sender share.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub(crate) link_up: bool,
    pub(crate) fault: Option<String>,
    pub(crate) run: Option<Run>,
}

/// The latest attempt the sender ran.
#[derive(Debug)]
pub(crate) struct Run {
    pub(crate) attempt: AttemptId,
    pub(crate) total: usize,
    pub(crate) acked: usize,
    pub(crate) state: RunState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RunState {
    Running,
    Paused,
    Succeeded,
    Cancelled,
    Failed(String),
}

impl RunState {
    pub(crate) fn active(&self) -> bool {
        matches!(self, Self::Running | Self::Paused)
    }
}

pub(crate) enum Command {
    Start {
        attempt: AttemptId,
        lines: Vec<String>,
        reply: Sender<StartOutcome>,
    },
    Control {
        action: Action,
        reply: Sender<()>,
    },
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Pause,
    Resume,
    Cancel,
}

/// The attempt being sent.
struct Stream {
    lines: Vec<String>,
    next: usize,
    paused: bool,
    cancel: bool,
}

/// How waiting for an answer ended.
enum Wait {
    Ok,
    Resend(u64),
    Fault,
    Lost,
    Aborted,
}

pub(crate) struct Worker<P> {
    port: P,
    firmware: Firmware,
    link: LinkConfig,
    shared: Arc<Mutex<Shared>>,
    commands: Receiver<Command>,
    stream: Option<Stream>,
    /// The line was lost during an attempt: stop the machine once it
    /// answers again.
    needs_stop: bool,
    aborted: bool,
    shutdown: bool,
}

impl<P: Port> Worker<P> {
    pub(crate) fn new(
        port: P,
        firmware: Firmware,
        link: LinkConfig,
        shared: Arc<Mutex<Shared>>,
        commands: Receiver<Command>,
    ) -> Self {
        Self {
            port,
            firmware,
            link,
            shared,
            commands,
            stream: None,
            needs_stop: false,
            aborted: false,
            shutdown: false,
        }
    }

    fn shared(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_run(&self, state: RunState) {
        if let Some(run) = self.shared().run.as_mut() {
            run.state = state;
        }
    }

    pub(crate) fn run(mut self) {
        while !self.shutdown {
            if self.stream.as_ref().is_some_and(|s| s.cancel) {
                self.finish_cancel();
            } else if self.stream.as_ref().is_some_and(|s| !s.paused) {
                self.poll();
                if !self.shutdown && self.stream.as_ref().is_some_and(|s| !s.paused && !s.cancel) {
                    self.send_next();
                }
            } else {
                match self.commands.recv_timeout(self.link.heartbeat_interval) {
                    Ok(command) => self.handle(command, false),
                    Err(RecvTimeoutError::Timeout) => self.heartbeat(),
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
    }

    fn poll(&mut self) {
        loop {
            match self.commands.try_recv() {
                Ok(command) => self.handle(command, true),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.shutdown = true;
                    return;
                }
            }
        }
    }

    /// Handles a command; `waiting` while an answer is awaited.
    fn handle(&mut self, command: Command, waiting: bool) {
        match command {
            Command::Start { reply, .. } if waiting => {
                let _ = reply.send(StartOutcome::Rejected {
                    reason: "MachineBusy".into(),
                });
            }
            Command::Start {
                attempt,
                lines,
                reply,
            } => {
                let outcome = self.start(attempt, lines);
                let _ = reply.send(outcome);
            }
            Command::Control { action, reply } => {
                self.control(action);
                let _ = reply.send(());
            }
            Command::Shutdown => self.shutdown = true,
        }
    }

    fn start(&mut self, attempt: AttemptId, lines: Vec<String>) -> StartOutcome {
        let rejected = |reason: &str| StartOutcome::Rejected {
            reason: reason.to_owned(),
        };
        {
            let shared = self.shared();
            if !shared.link_up {
                return rejected("Unreachable");
            }
            if shared.fault.is_some() {
                return rejected("MachineNotReady");
            }
        }
        if self.stream.is_some() {
            return rejected("MachineBusy");
        }

        // Nothing that makes the machine move has been sent yet.
        if let Some(prepare) = self.firmware.prepare() {
            if self.port.write(format!("{prepare}\n").as_bytes()).is_err() {
                self.link_lost();
                return rejected("Unreachable");
            }
            match self.wait_reply() {
                Wait::Ok => {}
                Wait::Fault => return rejected("MachineRefused"),
                _ => {
                    self.link_lost();
                    return rejected("Unreachable");
                }
            }
        }

        let total = lines.len();
        self.stream = Some(Stream {
            lines,
            next: 0,
            paused: false,
            cancel: false,
        });
        match self.exchange(0) {
            Wait::Ok => {
                self.shared().run = Some(Run {
                    attempt,
                    total,
                    acked: 1,
                    state: RunState::Running,
                });
                if let Some(stream) = self.stream.as_mut() {
                    stream.next = 1;
                }
                StartOutcome::Accepted
            }
            Wait::Fault => {
                self.stream = None;
                rejected("MachineRefused")
            }
            Wait::Lost | Wait::Resend(_) | Wait::Aborted => {
                // The first line may have reached the machine and run.
                self.stream = None;
                self.shared().run = Some(Run {
                    attempt,
                    total,
                    acked: 0,
                    state: RunState::Failed("ConnectionLost".into()),
                });
                self.link_lost();
                self.needs_stop = true;
                StartOutcome::Indeterminate
            }
        }
    }

    fn control(&mut self, action: Action) {
        let firmware = self.firmware;
        let Some(stream) = self.stream.as_mut() else {
            return;
        };
        match action {
            Action::Pause if !stream.paused => {
                stream.paused = true;
                if let Some(bytes) = firmware.pause_now() {
                    let _ = self.port.write(bytes);
                }
                self.set_run(RunState::Paused);
            }
            Action::Resume if stream.paused => {
                stream.paused = false;
                if let Some(bytes) = firmware.resume_now() {
                    let _ = self.port.write(bytes);
                }
                self.set_run(RunState::Running);
            }
            Action::Cancel => match firmware.reset() {
                Some(bytes) => {
                    self.stream = None;
                    self.aborted = true;
                    let _ = self.port.write(bytes);
                    self.set_run(RunState::Cancelled);
                }
                None => stream.cancel = true,
            },
            _ => {}
        }
    }

    fn finish_cancel(&mut self) {
        self.stream = None;
        self.stop_machine();
        self.set_run(RunState::Cancelled);
    }

    /// Stops the machine: a reset, or the stop lines one by one.
    fn stop_machine(&mut self) {
        if let Some(bytes) = self.firmware.reset() {
            if self.port.write(bytes).is_err() {
                self.link_lost();
                self.needs_stop = true;
            }
            return;
        }
        for line in self.firmware.stop_lines() {
            if self.port.write(format!("{line}\n").as_bytes()).is_err() {
                self.link_lost();
                self.needs_stop = true;
                return;
            }
            match self.wait_reply() {
                Wait::Lost => {
                    self.link_lost();
                    self.needs_stop = true;
                    return;
                }
                Wait::Aborted if self.shutdown => return,
                _ => {}
            }
        }
    }

    fn send_next(&mut self) {
        let Some(index) = self.stream.as_ref().map(|s| s.next) else {
            return;
        };
        match self.exchange(index) {
            Wait::Ok => {
                let Some(stream) = self.stream.as_mut() else {
                    return;
                };
                stream.next = index + 1;
                let done = stream.next == stream.lines.len();
                let mut shared = self.shared();
                if let Some(run) = shared.run.as_mut() {
                    run.acked = index + 1;
                    if done {
                        run.state = RunState::Succeeded;
                    }
                }
                drop(shared);
                if done {
                    self.stream = None;
                }
            }
            Wait::Fault => {
                self.stream = None;
                if let Some(bytes) = self.firmware.reset() {
                    let _ = self.port.write(bytes);
                }
                self.set_run(RunState::Failed("MachineError".into()));
            }
            Wait::Lost | Wait::Resend(_) => self.link_lost(),
            Wait::Aborted => {}
        }
    }

    /// Sends line `index` and waits for its answer, sending it again when
    /// the firmware asks.
    fn exchange(&mut self, index: usize) -> Wait {
        for _ in 0..MAX_RESENDS {
            let Some(line) = self.stream.as_ref().map(|s| s.lines[index].clone()) else {
                return Wait::Aborted;
            };
            let number = index as u64 + 1;
            if self
                .port
                .write(&self.firmware.frame(number, &line))
                .is_err()
            {
                return Wait::Lost;
            }
            match self.wait_reply() {
                Wait::Resend(n) if n == number => continue,
                Wait::Resend(_) => return Wait::Fault,
                other => return other,
            }
        }
        Wait::Lost
    }

    /// Waits for the answer to the last line written. After a resend
    /// request the firmware also sends `ok`, which is read here too.
    fn wait_reply(&mut self) -> Wait {
        self.aborted = false;
        let mut deadline = Instant::now() + self.link.reply_timeout;
        let mut resend = None;
        loop {
            self.poll();
            if self.aborted || self.shutdown {
                return Wait::Aborted;
            }
            let line = match self.port.read_line() {
                Err(_) => return Wait::Lost,
                Ok(None) if Instant::now() >= deadline => {
                    return resend.map_or(Wait::Lost, Wait::Resend);
                }
                Ok(None) => continue,
                Ok(Some(line)) => line,
            };
            self.note(&line);
            if self.aborted {
                return Wait::Aborted;
            }
            match self.firmware.parse(&line) {
                Reply::Ok => return resend.map_or(Wait::Ok, Wait::Resend),
                Reply::Resend(n) => {
                    resend = Some(n);
                    deadline = Instant::now() + self.link.reply_timeout;
                }
                Reply::Busy => deadline = Instant::now() + self.link.reply_timeout,
                Reply::Info => {}
                Reply::Fault(_) => return Wait::Fault,
            }
        }
    }

    /// Learns from any line: restarts, faults and GRBL status reports.
    fn note(&mut self, line: &str) {
        let restarted = match self.firmware {
            Firmware::Marlin => line == "start",
            Firmware::Grbl => line.starts_with("Grbl "),
        };
        if restarted {
            if self.firmware == Firmware::Marlin {
                self.shared().fault = None;
            }
            if self.stream.take().is_some() {
                self.set_run(RunState::Failed("MachineReset".into()));
                self.aborted = true;
            }
            return;
        }
        if let Some(status) = line.strip_prefix('<') {
            let state = status.split(['|', '>', ':']).next().unwrap_or_default();
            self.shared().fault = (state == "Alarm").then(|| "Alarm".into());
            return;
        }
        if let Reply::Fault(fault) = self.firmware.parse(line)
            && self.firmware.halts(&fault)
        {
            self.shared().fault = Some(fault);
        }
    }

    /// Checks that the firmware answers while nothing is being sent.
    fn heartbeat(&mut self) {
        if self.port.write(self.firmware.heartbeat()).is_err() {
            self.link_lost();
            return;
        }
        let mut deadline = Instant::now() + self.link.reply_timeout;
        loop {
            match self.port.read_line() {
                Err(_) => return self.link_lost(),
                Ok(None) if Instant::now() >= deadline => return self.link_lost(),
                Ok(None) => {}
                Ok(Some(line)) => {
                    self.note(&line);
                    if self.firmware.answers_heartbeat(&line) {
                        return self.link_restored();
                    }
                    if self.firmware.parse(&line) == Reply::Busy {
                        deadline = Instant::now() + self.link.reply_timeout;
                    }
                }
            }
        }
    }

    fn link_restored(&mut self) {
        self.shared().link_up = true;
        if self.needs_stop {
            self.needs_stop = false;
            self.stop_machine();
        }
    }

    fn link_lost(&mut self) {
        self.shared().link_up = false;
        if self.stream.take().is_some() {
            self.needs_stop = true;
            self.set_run(RunState::Failed("ConnectionLost".into()));
        }
    }
}
