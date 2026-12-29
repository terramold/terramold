//! The workshop: turns the work people send from terramold.com into Jobs
//! on this computer's machines and tells the site how it goes (ADR 0009).
//!
//! Each cycle observes every machine, records the Jobs that ended, takes in
//! new Batches, splits them over the machines and sends at most one Job at a
//! time to each machine. A Job leaves for its machine only once, even across
//! restarts: the [`Ledger`] remembers which Jobs left.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use terramold_agent::Site;
use terramold_batch::documents::status_document;
use terramold_batch::{Batch, BatchPhase, Candidate, JobState, Part, PlannedJob, plan};
use terramold_driver::Driver;
use terramold_model::{Control, JobPhase, MachinePhase, PauseSource, TaskKind};
use terramold_prepare::Registry;
use terramold_prepare::limits::MachineProfile;

use crate::cloud::{Cloud, JobReport, MachineReport, Report, TaskReport, Work};
use crate::work::{Files, materialize};

/// Seconds a busy machine is expected to need before it is free, when
/// nothing better is known.
const BUSY_SECONDS: f64 = 3600.0;

/// What the workshop needs from terramold.com.
pub trait Port {
    /// Replaces what the site shows about this computer.
    fn report(&mut self, report: &Report) -> Result<(), String>;
    /// The work people sent.
    fn work(&mut self) -> Result<Work, String>;
    /// Says how a Batch goes.
    fn update_batch(&mut self, name: &str, status: &Value) -> Result<(), String>;
}

impl Port for Cloud<'_> {
    fn report(&mut self, report: &Report) -> Result<(), String> {
        Cloud::report(self, report)
    }

    fn work(&mut self) -> Result<Work, String> {
        Cloud::work(self)
    }

    fn update_batch(&mut self, name: &str, status: &Value) -> Result<(), String> {
        Cloud::update_batch(self, name, status)
    }
}

/// One machine of this computer.
pub struct Station<D> {
    /// The agent's view of the machine and its Jobs.
    pub site: Site<D>,
    /// How the planner sees the machine: processes, labels and settings.
    pub candidate: Candidate,
    /// The limits prepared programs are checked against.
    pub profile: MachineProfile,
    /// The driver's name, shown on the site.
    pub driver: String,
}

impl<D> std::fmt::Debug for Station<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Station")
            .field("candidate", &self.candidate)
            .field("driver", &self.driver)
            .finish_non_exhaustive()
    }
}

impl<D: Driver> Station<D> {
    /// A machine offering `processes`, driven by `driver`.
    pub fn new(site: Site<D>, processes: &[&str], driver: &str, profile: MachineProfile) -> Self {
        let candidate = Candidate::new(&site.machine().name, processes);
        Self {
            site,
            candidate,
            profile,
            driver: driver.to_owned(),
        }
    }

    /// The machine's name.
    pub fn name(&self) -> &str {
        &self.candidate.name
    }

    fn active_job(&self) -> Option<&terramold_model::Job> {
        self.site.jobs().find(|j| !j.status.phase.is_terminal())
    }

    fn usable(&self) -> bool {
        !matches!(
            self.site.machine().status.phase,
            MachinePhase::Offline | MachinePhase::Error | MachinePhase::Maintenance
        )
    }
}

/// What must survive a restart: the Batches and the Jobs that left for a
/// machine.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ledger {
    /// Batches by name.
    pub batches: BTreeMap<String, Batch>,
    /// Jobs sent to a machine and not yet recorded as ended.
    pub sent: BTreeSet<String>,
    /// When each finished Batch ended, in seconds since the Unix epoch.
    pub finished: BTreeMap<String, u64>,
}

/// Reads the ledger saved at `path`; no file means nothing was placed yet.
pub fn load_ledger(path: &Path) -> Result<Ledger, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Saves the ledger at `path`, replacing the old file only once the new
/// one is complete.
pub fn save_ledger(path: &Path, ledger: &Ledger) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let text = serde_json::to_string_pretty(ledger).map_err(|e| e.to_string())?;
    let partial = path.with_extension("partial");
    std::fs::write(&partial, text).map_err(fail)?;
    std::fs::rename(&partial, path).map_err(fail)
}

/// What a cycle uses to prepare Jobs.
pub struct Context<'a> {
    /// Fetches recipe and prepared files.
    pub files: &'a dyn Files,
    /// The preparers of this computer.
    pub registry: &'a Registry,
    /// Where preparers write.
    pub work_dir: &'a Path,
}

impl std::fmt::Debug for Context<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Context")
            .field("work_dir", &self.work_dir)
            .finish_non_exhaustive()
    }
}

/// The machines of this computer and the work placed on them.
pub struct Workshop<D> {
    stations: Vec<Station<D>>,
    ledger: Ledger,
    parts: BTreeMap<String, Part>,
    queue: Vec<PlannedJob>,
    reported: BTreeMap<String, Value>,
}

impl<D> std::fmt::Debug for Workshop<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workshop")
            .field("stations", &self.stations)
            .field("ledger", &self.ledger)
            .finish_non_exhaustive()
    }
}

fn batch_terminal(phase: BatchPhase) -> bool {
    matches!(
        phase,
        BatchPhase::Succeeded | BatchPhase::Failed | BatchPhase::Cancelled
    )
}

fn task_text(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::RemovePart => "Remove the finished part and clear the build plate.",
        TaskKind::LoadMaterial => "Load the material this job needs.",
        TaskKind::ConfirmPresence => "Confirm someone is at the machine.",
        TaskKind::StartWork => "Start the job on the machine.",
        TaskKind::ConfirmOutcome => "Check the result and say whether it came out right.",
        TaskKind::ResolveInterruption => "The machine stopped. Check it and decide what to do.",
        TaskKind::ChangeBuildPlate => "Change the build plate.",
        TaskKind::SetWorkOrigin => "Set the work origin on the machine.",
        TaskKind::PostProcess => "Finish the part by hand.",
        TaskKind::Custom => "Do what the machine asks for.",
    }
}

fn pause_name(source: PauseSource) -> String {
    match source {
        PauseSource::Requester => "requester",
        PauseSource::Operator => "operator",
        PauseSource::Agent => "agent",
        PauseSource::Machine => "machine",
    }
    .to_owned()
}

fn phase_name(phase: MachinePhase) -> String {
    serde_json::to_value(phase)
        .ok()
        .and_then(|v| v.as_str().map(str::to_lowercase))
        .unwrap_or_else(|| "unknown".to_owned())
}

impl<D: Driver> Workshop<D> {
    /// A workshop with nothing placed yet.
    pub fn new(stations: Vec<Station<D>>) -> Self {
        Self::restore(stations, Ledger::default())
    }

    /// A workshop after a restart. Jobs that had left for a machine are no
    /// longer watched, so they count as failed: the Batch replaces them if it
    /// may. Jobs that never left go back to their Batch.
    pub fn restore(stations: Vec<Station<D>>, mut ledger: Ledger) -> Self {
        let sent = std::mem::take(&mut ledger.sent);
        for batch in ledger.batches.values_mut() {
            let open: Vec<String> = batch
                .status
                .jobs
                .iter()
                .filter(|j| j.state == JobState::Running)
                .map(|j| j.name.clone())
                .collect();
            for job in open {
                if sent.contains(&job) {
                    batch.record(&job, false);
                } else {
                    batch.withdraw(&job);
                }
            }
        }
        Self {
            stations,
            ledger,
            parts: BTreeMap::new(),
            queue: Vec::new(),
            reported: BTreeMap::new(),
        }
    }

    /// What to save so a restart never sends a Job twice.
    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// The machines.
    pub fn stations(&self) -> &[Station<D>] {
        &self.stations
    }

    /// The machines, to drive them.
    pub fn stations_mut(&mut self) -> &mut [Station<D>] {
        &mut self.stations
    }

    /// A Batch by name.
    pub fn batch(&self, name: &str) -> Option<&Batch> {
        self.ledger.batches.get(name)
    }

    /// Runs one cycle at `now` on the agent's clock; `wall` is seconds since
    /// the Unix epoch. Every step runs even when the site cannot be reached;
    /// the first error is returned at the end.
    pub fn cycle(
        &mut self,
        port: &mut dyn Port,
        context: &Context<'_>,
        now: f64,
        wall: u64,
    ) -> Result<(), String> {
        let mut errors = Vec::new();
        for station in &mut self.stations {
            station.site.reconcile(now);
        }
        self.record_outcomes();
        match port.work() {
            Ok(work) => self.take_in(work),
            Err(e) => errors.push(e),
        }
        self.apply_control();
        self.place();
        self.dispatch(context, now);
        if let Err(e) = port.report(&self.report()) {
            errors.push(e);
        }
        errors.extend(self.send_statuses(port, wall));
        errors.into_iter().next().map_or(Ok(()), Err)
    }

    fn record_outcomes(&mut self) {
        let ended: Vec<(String, bool)> = self
            .ledger
            .sent
            .iter()
            .filter_map(|name| {
                self.stations
                    .iter()
                    .find_map(|s| s.site.job(name))
                    .filter(|j| j.status.phase.is_terminal())
                    .map(|j| (name.clone(), j.status.phase == JobPhase::Succeeded))
            })
            .collect();
        for (job, succeeded) in ended {
            self.ledger.sent.remove(&job);
            for batch in self.ledger.batches.values_mut() {
                batch.record(&job, succeeded);
            }
        }
    }

    fn take_in(&mut self, work: Work) {
        for part in work.parts {
            self.parts.insert(part.name.clone(), part);
        }
        for incoming in work.batches {
            match self.ledger.batches.get_mut(&incoming.name) {
                Some(known) => {
                    known.control = incoming.control;
                    known.machine_selector = incoming.machine_selector;
                    known.on_failure = incoming.on_failure;
                }
                None => {
                    self.ledger.batches.insert(incoming.name.clone(), incoming);
                }
            }
        }
        for name in work.cancel {
            if let Some(batch) = self.ledger.batches.get_mut(&name) {
                batch.control = Control::Cancel;
            }
        }
        for task in work.done_tasks {
            for station in &mut self.stations {
                if station.site.task(&task).is_some() {
                    // A task already done or unknown here is not an error.
                    let _ = station.site.complete_task(&task);
                }
            }
        }
    }

    fn apply_control(&mut self) {
        let batches = &mut self.ledger.batches;
        self.queue.retain(|job| match batches.get_mut(&job.batch) {
            Some(batch) if batch.control == Control::Cancel => {
                batch.withdraw(&job.name);
                false
            }
            Some(_) => true,
            None => false,
        });
    }

    fn candidates(&self) -> Vec<Candidate> {
        self.stations
            .iter()
            .filter(|s| s.usable())
            .map(|s| {
                let waiting = self.queue.iter().filter(|j| j.machine == s.name()).count();
                let busy = usize::from(s.active_job().is_some()) + waiting;
                let mut candidate = s.candidate.clone();
                candidate.free_in_seconds = BUSY_SECONDS * busy as f64;
                candidate
            })
            .collect()
    }

    fn place(&mut self) {
        let parts: Vec<Part> = self.parts.values().cloned().collect();
        let names: Vec<String> = self
            .ledger
            .batches
            .iter()
            .filter(|(_, b)| !batch_terminal(b.status.phase))
            .map(|(name, _)| name.clone())
            .collect();
        for name in names {
            let candidates = self.candidates();
            let Some(batch) = self.ledger.batches.get_mut(&name) else {
                continue;
            };
            let planned = plan(batch, &parts, &candidates);
            self.queue.extend(planned);
        }
    }

    fn dispatch(&mut self, context: &Context<'_>, now: f64) {
        for index in 0..self.stations.len() {
            if self.stations[index].active_job().is_some() || !self.stations[index].usable() {
                continue;
            }
            let name = self.stations[index].name().to_owned();
            let batches = &self.ledger.batches;
            let Some(position) = self.queue.iter().position(|j| {
                j.machine == name
                    && batches
                        .get(&j.batch)
                        .is_some_and(|b| b.control == Control::Run)
            }) else {
                continue;
            };
            let planned = self.queue.remove(position);
            let station = &mut self.stations[index];
            let result = materialize(
                &planned,
                context.files,
                context.registry,
                &station.profile,
                context.work_dir,
            )
            .map_err(|e| e.to_string())
            .and_then(|ready| {
                station.site.add_input(&ready.job.input.uri, ready.bytes);
                station.site.submit(ready.job).map_err(|e| e.to_string())
            });
            match result {
                Ok(()) => {
                    self.ledger.sent.insert(planned.name.clone());
                    station.site.reconcile(now);
                }
                Err(message) => self.fail_batch(&planned, &message),
            }
        }
    }

    /// A Job that cannot be prepared or accepted fails its Batch: the same
    /// file would fail again on every attempt.
    fn fail_batch(&mut self, planned: &PlannedJob, message: &str) {
        let Some(batch) = self.ledger.batches.get_mut(&planned.batch) else {
            return;
        };
        batch.record(&planned.name, false);
        let batch_name = batch.name.clone();
        self.queue.retain(|job| {
            if job.batch == batch_name {
                batch.withdraw(&job.name);
                false
            } else {
                true
            }
        });
        batch.status.phase = BatchPhase::Failed;
        batch.status.message = Some(format!(
            "Copies of {} cannot be made on {}: {message}",
            planned.part, planned.machine
        ));
    }

    fn part_of(&self, job: &str) -> Option<&str> {
        self.ledger
            .batches
            .values()
            .flat_map(|b| &b.status.jobs)
            .find(|j| j.name == job)
            .map(|j| j.part.as_str())
    }

    /// What the site shows about this computer now.
    pub fn report(&self) -> Report {
        let machines = self
            .stations
            .iter()
            .map(|s| MachineReport {
                key: s.name().to_owned(),
                name: s.name().to_owned(),
                process: s
                    .candidate
                    .processes
                    .first()
                    .map(|p| p.trim_start_matches("terramold.com/").to_owned())
                    .unwrap_or_default(),
                driver: s.driver.clone(),
                model: None,
                volume_mm: None,
                state: phase_name(s.site.machine().status.phase),
                materials: Vec::new(),
                job: s.active_job().map(|job| JobReport {
                    name: Some(job.name.clone()),
                    title: self.part_of(&job.name).unwrap_or(&job.name).to_owned(),
                    progress: (job.status.progress.unwrap_or(0.0) * 100.0).clamp(0.0, 100.0),
                    ends_at: None,
                    pause: job.status.pause.as_ref().map(|p| pause_name(p.source)),
                }),
            })
            .collect();
        let tasks = self
            .stations
            .iter()
            .flat_map(|s| {
                s.site.open_tasks().map(|t| TaskReport {
                    key: t.name.clone(),
                    machine_key: s.name().to_owned(),
                    text: task_text(t.kind).to_owned(),
                })
            })
            .collect();
        Report { machines, tasks }
    }

    fn send_statuses(&mut self, port: &mut dyn Port, wall: u64) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, batch) in &self.ledger.batches {
            if batch_terminal(batch.status.phase) {
                self.ledger.finished.entry(name.clone()).or_insert(wall);
            }
            let status = status_document(&batch.status, self.ledger.finished.get(name).copied());
            if self.reported.get(name) == Some(&status) {
                continue;
            }
            match port.update_batch(name, &status) {
                Ok(()) => {
                    self.reported.insert(name.clone(), status);
                }
                Err(e) => errors.push(e),
            }
        }
        errors
    }
}
