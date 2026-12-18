//! Batches that spread copies of Parts over the machines of a site.
//!
//! This crate implements ADR 0009 of the
//! [specification](https://github.com/terramold/spec): a [`Part`] carries
//! recipes, ready-to-make files that its author tested, and a [`Batch`] asks
//! for copies of Parts. [`plan`] splits a Batch into Jobs: it gives each run
//! of a recipe to the capable machine that is free soonest, keeps the
//! author's intent and replaces the machine-bound settings with the
//! machine's own values.
//!
//! A failed attempt is never retried here. When copies fail and the Batch
//! replaces them, the next [`plan`] creates a new Job for them, which still
//! waits for its machine's preconditions like any other.

pub mod documents;
mod fit;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use terramold_model::{Control, Input, Job};

pub use fit::check_intent;

/// How long one run of a recipe takes when the recipe gives no estimate.
pub const DEFAULT_RUN_SECONDS: f64 = 3600.0;

/// What to make, independent of any machine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    /// Unique name within the site.
    pub name: String,
    /// Ready-to-make files, one or more per process.
    pub recipes: Vec<Recipe>,
}

/// A ready-to-make file for one process, made and tested by the Part's
/// author.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recipe {
    /// Name of the recipe within the Part.
    pub name: String,
    /// The process profile, such as `fdm`.
    pub process: String,
    /// The recipe file, such as a 3MF project with print settings.
    pub file: Input,
    /// The Preparer that reads the file.
    pub preparer: String,
    /// The Preparer version, exact or as a range.
    pub version: Option<String>,
    /// The material preset the recipe was made for.
    pub material_preset: Option<String>,
    /// Copies of the Part made by one run.
    pub copies_per_run: u32,
    /// How long one run takes, if the author or a Preparer estimated it.
    pub run_seconds: Option<f64>,
    /// Settings that carry the author's intent, kept on every machine.
    pub intent: Map<String, Value>,
    /// Settings replaced with the target machine's own values.
    pub machine_bound: Vec<String>,
    /// Machine inputs already prepared from this recipe.
    pub prepared: Vec<Prepared>,
}

/// A machine input already prepared from a recipe for some machines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    /// The one machine it was prepared for, if it names one.
    pub machine: Option<String>,
    /// Labels a machine must carry to use it, when no machine is named.
    pub labels: BTreeMap<String, String>,
    /// The prepared machine input.
    pub input: Input,
}

impl Prepared {
    fn fits(&self, candidate: &Candidate) -> bool {
        match &self.machine {
            Some(name) => *name == candidate.name,
            None => !self.labels.is_empty() && candidate.matches(&self.labels),
        }
    }
}

/// Copies of one Part that a Batch asks for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchItem {
    /// The Part to make.
    pub part: String,
    /// How many copies.
    pub quantity: u32,
    /// Recipes that may be used, in order of preference; any when empty.
    pub recipes: Vec<String>,
}

impl BatchItem {
    /// Asks for `quantity` copies of `part`, with any recipe.
    pub fn new(part: &str, quantity: u32) -> Self {
        Self {
            part: part.to_owned(),
            quantity,
            recipes: Vec::new(),
        }
    }
}

/// What a Batch does when copies fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OnFailure {
    /// Create a new Job for the copies that failed.
    #[default]
    Replace,
    /// Fail the Batch.
    Stop,
}

/// The phase of a Batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BatchPhase {
    /// No Job created yet.
    Pending,
    /// Jobs are running or copies remain to place.
    Running,
    /// The Batch is paused and creates no Jobs.
    Paused,
    /// Every copy was made.
    Succeeded,
    /// Copies failed and the Batch stops, or no machine can make them.
    Failed,
    /// The Batch was cancelled.
    Cancelled,
}

/// What became of the copies of one Job of a Batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobState {
    /// The Job has not finished.
    Running,
    /// The Job made its copies.
    Made,
    /// The Job failed.
    Failed,
    /// The Job was never sent to its machine and its copies went back to
    /// the Batch.
    Withdrawn,
}

/// A Job that a Batch created.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchJob {
    /// The Job's name.
    pub name: String,
    /// The Part it makes.
    pub part: String,
    /// Copies one successful attempt makes.
    pub copies: u32,
    /// What became of them.
    pub state: JobState,
}

/// Copies of one Part, by state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemStatus {
    /// The Part.
    pub part: String,
    /// Copies asked for.
    pub requested: u32,
    /// Copies in Jobs that have not finished.
    pub running: u32,
    /// Copies made.
    pub made: u32,
    /// Copies in Jobs that failed.
    pub failed: u32,
}

/// The observed state of a Batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchStatus {
    /// Current phase.
    pub phase: BatchPhase,
    /// Copies per Part.
    pub items: Vec<ItemStatus>,
    /// Jobs created, oldest first.
    pub jobs: Vec<BatchJob>,
    /// Why copies cannot be placed.
    pub message: Option<String>,
}

/// A request for copies of Parts on one site.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Batch {
    /// Unique name within the site.
    pub name: String,
    /// The Parts and how many copies of each.
    pub items: Vec<BatchItem>,
    /// Labels a machine must carry to be used.
    pub machine_selector: BTreeMap<String, String>,
    /// What to do when copies fail.
    pub on_failure: OnFailure,
    /// What the requester wants to happen.
    pub control: Control,
    /// Observed state, written by the agent.
    pub status: BatchStatus,
}

impl Batch {
    /// Creates a pending Batch.
    pub fn new(name: &str, items: Vec<BatchItem>) -> Self {
        let status = BatchStatus {
            phase: BatchPhase::Pending,
            items: items
                .iter()
                .map(|item| ItemStatus {
                    part: item.part.clone(),
                    requested: item.quantity,
                    running: 0,
                    made: 0,
                    failed: 0,
                })
                .collect(),
            jobs: Vec::new(),
            message: None,
        };
        Self {
            name: name.to_owned(),
            items,
            machine_selector: BTreeMap::new(),
            on_failure: OnFailure::Replace,
            control: Control::Run,
            status,
        }
    }

    /// Records that the Job named `job` ended, with its copies made or
    /// failed. Unknown or already finished Jobs are ignored.
    pub fn record(&mut self, job: &str, succeeded: bool) {
        let Some(entry) = self
            .status
            .jobs
            .iter_mut()
            .find(|j| j.name == job && j.state == JobState::Running)
        else {
            return;
        };
        entry.state = if succeeded {
            JobState::Made
        } else {
            JobState::Failed
        };
        let (part, copies) = (entry.part.clone(), entry.copies);
        if let Some(item) = self.status.items.iter_mut().find(|i| i.part == part) {
            item.running = item.running.saturating_sub(copies);
            if succeeded {
                item.made += copies;
            } else {
                item.failed += copies;
            }
        }
    }

    /// Takes back a Job that was planned but never sent to its machine, such
    /// as when the Batch is cancelled. Its copies are neither made nor
    /// failed; its name is not reused.
    pub fn withdraw(&mut self, job: &str) {
        let Some(entry) = self
            .status
            .jobs
            .iter_mut()
            .find(|j| j.name == job && j.state == JobState::Running)
        else {
            return;
        };
        entry.state = JobState::Withdrawn;
        let (part, copies) = (entry.part.clone(), entry.copies);
        if let Some(item) = self.status.items.iter_mut().find(|i| i.part == part) {
            item.running = item.running.saturating_sub(copies);
        }
    }

    fn remaining(&self, index: usize) -> u32 {
        let item = &self.status.items[index];
        item.requested
            .saturating_sub(item.made)
            .saturating_sub(item.running)
    }
}

/// A machine the Batch may use, as the agent sees it now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    /// The machine's name.
    pub name: String,
    /// Process profiles it offers.
    pub processes: Vec<String>,
    /// Its labels.
    pub labels: BTreeMap<String, String>,
    /// Its own values for machine-bound settings, such as `nozzleDiameter`.
    pub settings: Map<String, Value>,
    /// Seconds until it is free for new work.
    pub free_in_seconds: f64,
}

impl Candidate {
    /// A machine offering `processes`, free now, with no labels or settings.
    pub fn new(name: &str, processes: &[&str]) -> Self {
        Self {
            name: name.to_owned(),
            processes: processes.iter().map(|p| (*p).to_owned()).collect(),
            labels: BTreeMap::new(),
            settings: Map::new(),
            free_in_seconds: 0.0,
        }
    }

    /// Adds a label.
    #[must_use]
    pub fn with_label(mut self, key: &str, value: &str) -> Self {
        self.labels.insert(key.to_owned(), value.to_owned());
        self
    }

    /// Adds the machine's value for a setting.
    #[must_use]
    pub fn with_setting(mut self, key: &str, value: Value) -> Self {
        self.settings.insert(key.to_owned(), value);
        self
    }

    /// Sets when the machine is free for new work.
    #[must_use]
    pub fn free_in(mut self, seconds: f64) -> Self {
        self.free_in_seconds = seconds;
        self
    }

    fn matches(&self, labels: &BTreeMap<String, String>) -> bool {
        labels.iter().all(|(k, v)| self.labels.get(k) == Some(v))
    }

    /// Why `recipe` cannot run on this machine, or `None` if it can.
    pub fn refuses(&self, recipe: &Recipe) -> Option<String> {
        if !self.processes.contains(&recipe.process) {
            return Some(format!("does not offer {}", recipe.process));
        }
        if let Some(missing) = recipe
            .machine_bound
            .iter()
            .find(|key| !self.settings.contains_key(*key))
        {
            return Some(format!("does not report {missing}"));
        }
        check_intent(&recipe.intent, &self.settings).err()
    }
}

/// How a planned Job gets its machine input.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum PlannedInput {
    /// A machine input already prepared for this machine.
    Prepared(Input),
    /// The recipe file, to prepare on the machine's agent.
    Prepare {
        /// The recipe file.
        file: Input,
        /// The Preparer to run.
        preparer: String,
        /// The Preparer version.
        version: Option<String>,
        /// The material preset.
        material_preset: Option<String>,
        /// The author's intent with the machine's own values.
        settings: Map<String, Value>,
    },
}

/// A Job the plan creates.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedJob {
    /// The Job's name, unique within the Batch.
    pub name: String,
    /// The Batch that created it.
    pub batch: String,
    /// The Part it makes.
    pub part: String,
    /// The recipe it uses.
    pub recipe: String,
    /// The process profile.
    pub process: String,
    /// The machine it is pinned to.
    pub machine: String,
    /// Copies one successful attempt makes.
    pub copies: u32,
    /// Seconds from now until its machine should be free for it.
    pub start_after: f64,
    /// Its machine input.
    pub input: PlannedInput,
}

impl PlannedJob {
    /// The pending Job for the agent.
    pub fn to_job(&self) -> Job {
        let input = match &self.input {
            PlannedInput::Prepared(input) => input.clone(),
            PlannedInput::Prepare { file, .. } => file.clone(),
        };
        Job::new(&self.name, &self.process, input)
    }
}

/// Splits what is left of `batch` into Jobs over `machines` and records them
/// in its status. Returns the new Jobs; none when the Batch is paused,
/// cancelled or finished.
pub fn plan(batch: &mut Batch, parts: &[Part], machines: &[Candidate]) -> Vec<PlannedJob> {
    let mut planned = Vec::new();
    match batch.control {
        Control::Cancel => {
            batch.status.phase = BatchPhase::Cancelled;
            return planned;
        }
        Control::Pause => {
            batch.status.phase = BatchPhase::Paused;
            return planned;
        }
        Control::Run => {}
    }
    let any_failed = batch.status.items.iter().any(|i| i.failed > 0);
    if batch.on_failure == OnFailure::Stop && any_failed {
        batch.status.phase = BatchPhase::Failed;
        return planned;
    }

    let mut free: Vec<f64> = machines.iter().map(|m| m.free_in_seconds).collect();
    let mut problems = Vec::new();
    for index in 0..batch.items.len() {
        let item = batch.items[index].clone();
        let Some(part) = parts.iter().find(|p| p.name == item.part) else {
            problems.push(format!("Part {} is not known.", item.part));
            continue;
        };
        let recipes = preferred(part, &item);
        let mut refusals = Vec::new();
        let usable: Vec<(usize, &Recipe)> = machines
            .iter()
            .enumerate()
            .filter(|(_, m)| m.matches(&batch.machine_selector))
            .filter_map(|(i, m)| match first_fit(m, &recipes) {
                Ok(recipe) => Some((i, recipe)),
                Err(reason) => {
                    refusals.push(format!("{}: {reason}", m.name));
                    None
                }
            })
            .collect();

        while batch.remaining(index) > 0 {
            let Some(&(machine, recipe)) = usable
                .iter()
                .min_by(|a, b| free[a.0].total_cmp(&free[b.0]).then(a.0.cmp(&b.0)))
            else {
                problems.push(no_machine(&item.part, &refusals));
                break;
            };
            let copies = recipe.copies_per_run.max(1).min(batch.remaining(index));
            let job = planned_job(
                batch,
                part,
                recipe,
                &machines[machine],
                copies,
                free[machine],
            );
            free[machine] += recipe.run_seconds.unwrap_or(DEFAULT_RUN_SECONDS);
            batch.status.items[index].running += copies;
            batch.status.jobs.push(BatchJob {
                name: job.name.clone(),
                part: part.name.clone(),
                copies,
                state: JobState::Running,
            });
            planned.push(job);
        }
    }

    let done = batch.status.items.iter().all(|i| i.made >= i.requested);
    let running = batch.status.items.iter().any(|i| i.running > 0);
    batch.status.message = (!problems.is_empty()).then(|| problems.join(" "));
    batch.status.phase = if done {
        BatchPhase::Succeeded
    } else if !problems.is_empty() && !running {
        BatchPhase::Failed
    } else if batch.status.jobs.is_empty() {
        BatchPhase::Pending
    } else {
        BatchPhase::Running
    };
    planned
}

fn preferred<'a>(part: &'a Part, item: &BatchItem) -> Vec<&'a Recipe> {
    if item.recipes.is_empty() {
        return part.recipes.iter().collect();
    }
    item.recipes
        .iter()
        .filter_map(|name| part.recipes.iter().find(|r| r.name == *name))
        .collect()
}

fn first_fit<'a>(machine: &Candidate, recipes: &[&'a Recipe]) -> Result<&'a Recipe, String> {
    let mut reasons = Vec::new();
    for recipe in recipes {
        match machine.refuses(recipe) {
            None => return Ok(recipe),
            Some(reason) => reasons.push(format!("recipe {} {reason}", recipe.name)),
        }
    }
    if reasons.is_empty() {
        reasons.push("no recipe allowed".to_owned());
    }
    Err(reasons.join("; "))
}

fn no_machine(part: &str, refusals: &[String]) -> String {
    if refusals.is_empty() {
        format!("No machine can make {part}.")
    } else {
        format!("No machine can make {part} ({}).", refusals.join("; "))
    }
}

fn planned_job(
    batch: &Batch,
    part: &Part,
    recipe: &Recipe,
    machine: &Candidate,
    copies: u32,
    start_after: f64,
) -> PlannedJob {
    let input = match recipe.prepared.iter().find(|p| p.fits(machine)) {
        Some(prepared) => PlannedInput::Prepared(prepared.input.clone()),
        None => {
            let mut settings = recipe.intent.clone();
            for key in &recipe.machine_bound {
                if let Some(value) = machine.settings.get(key) {
                    settings.insert(key.clone(), value.clone());
                }
            }
            PlannedInput::Prepare {
                file: recipe.file.clone(),
                preparer: recipe.preparer.clone(),
                version: recipe.version.clone(),
                material_preset: recipe.material_preset.clone(),
                settings,
            }
        }
    };
    PlannedJob {
        name: format!("{}-{}", batch.name, batch.status.jobs.len() + 1),
        batch: batch.name.clone(),
        part: part.name.clone(),
        recipe: recipe.name.clone(),
        process: recipe.process.clone(),
        machine: machine.name.clone(),
        copies,
        start_after,
        input,
    }
}
