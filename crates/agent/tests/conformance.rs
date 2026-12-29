//! Runs the Agent scenarios of the Terramold conformance suite (section 7.3
//! of the specification) against this Agent and the simulated machine.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use terramold_agent::{AgentConfig, Interruption, Resolution, Site, SubmitError};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::lifecycle::Actor;
use terramold_model::{ConditionStatus, Input, Job, Machine, RetryPolicy, digest};

/// The simulator and the Agent advance together in steps of this length.
const TICK: f64 = 5.0;

fn suite() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/agent")
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} must be a string"))
}

fn number(v: &Value, key: &str) -> f64 {
    v[key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} must be a number"))
}

fn status(s: &str) -> ConditionStatus {
    match s {
        "True" => ConditionStatus::True,
        "False" => ConditionStatus::False,
        _ => ConditionStatus::Unknown,
    }
}

fn actor(s: &str) -> Actor {
    match s {
        "Operator" => Actor::Operator,
        "Requester" => Actor::Requester,
        other => panic!("unknown principal {other}"),
    }
}

fn fault(f: &Value) -> Fault {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let start = f["start"].as_u64().expect("start") as u32;
    match text(f, "kind") {
        "FailAttempt" => Fault::FailAttempt {
            start,
            at_fraction: number(f, "atFraction"),
            reason: text(f, "reason").to_owned(),
        },
        "LoseContactOnStart" => Fault::LoseContactOnStart {
            start,
            for_seconds: number(f, "forSeconds"),
        },
        "Interrupt" => Fault::Interrupt {
            start,
            at_fraction: number(f, "atFraction"),
            reason: f["reason"].as_str().map(str::to_owned),
        },
        other => panic!("unknown fault {other}"),
    }
}

struct Run {
    id: String,
    site: Site<SimulatedMachine>,
    inputs: serde_json::Map<String, Value>,
    now: f64,
}

impl Run {
    fn new(scenario: &Value) -> Self {
        let m = &scenario["machine"];
        assert_eq!(text(m, "process"), "fdm", "only fdm scenarios exist so far");
        let mut machine = Machine::new(text(m, "name"));
        machine.unattended = m["unattended"].as_bool().expect("unattended");
        if let Some(l) = m.get("fdmLimits") {
            machine.fdm_limits = Some(FdmLimits {
                max_nozzle_temperature: number(l, "maxNozzleTemperature"),
                max_bed_temperature: number(l, "maxBedTemperature"),
            });
        }
        for (kind, value) in m["conditions"].as_object().expect("conditions") {
            machine
                .status
                .conditions
                .set(kind, status(value.as_str().expect("status")));
        }
        let sim = &scenario["simulator"];
        let sim = SimulatedMachine::new(SimConfig {
            attempt_duration: number(sim, "attemptSeconds"),
            faults: sim["faults"]
                .as_array()
                .expect("faults")
                .iter()
                .map(fault)
                .collect(),
        });
        let config = AgentConfig {
            start_timeout: number(&scenario["agent"], "startTimeoutSeconds"),
        };
        let mut site = Site::new(machine, sim, config);
        let inputs = scenario["inputs"].as_object().expect("inputs").clone();
        for (uri, content) in &inputs {
            site.add_input(uri, content.as_str().expect("input").as_bytes().to_vec());
        }
        Self {
            id: text(scenario, "id").to_owned(),
            site,
            inputs,
            now: 0.0,
        }
    }

    fn content(&self, uri: &str) -> &[u8] {
        self.inputs[uri].as_str().expect("input").as_bytes()
    }

    fn task_of(&self, kind: &str, job: Option<&str>) -> Option<String> {
        self.site
            .open_tasks()
            .find(|t| {
                format!("{:?}", t.kind) == kind && job.is_none_or(|j| t.job.as_deref() == Some(j))
            })
            .map(|t| t.name.clone())
    }

    /// Runs one step; returns whether the Agent accepted it, when the step
    /// is something the Agent may refuse.
    fn step(&mut self, step: &Value) -> Option<Result<(), String>> {
        if let Some(s) = step.get("submit") {
            let input = text(s, "input");
            let declared = s.get("digestOf").and_then(Value::as_str).unwrap_or(input);
            let declared = if self.inputs.contains_key(declared) {
                digest::sha256(self.content(declared))
            } else {
                digest::sha256(b"")
            };
            let mut job = Job::new(
                text(s, "job"),
                "fdm",
                Input::new("toolpath", input, &declared, "text/x-gcode"),
            );
            if let Some(r) = s.get("retry") {
                #[allow(clippy::cast_possible_truncation)]
                let max_attempts = r["maxAttempts"].as_u64().expect("maxAttempts") as u32;
                job.retry_policy = RetryPolicy {
                    max_attempts,
                    retry_on: r["retryOn"]
                        .as_array()
                        .expect("retryOn")
                        .iter()
                        .map(|v| v.as_str().expect("reason").to_owned())
                        .collect(),
                };
            }
            return Some(self.site.submit(job).map_err(|e| match e {
                SubmitError::LimitExceeded(_) => "LimitExceeded".to_owned(),
                SubmitError::DigestMismatch => "DigestMismatch".to_owned(),
                SubmitError::InputNotFound => "InputNotFound".to_owned(),
                SubmitError::DuplicateName => "DuplicateName".to_owned(),
                other => format!("{other:?}"),
            }));
        }
        if let Some(seconds) = step.get("advance").and_then(Value::as_f64) {
            let mut elapsed = 0.0;
            while elapsed < seconds {
                self.site.driver_mut().advance(TICK);
                self.now += TICK;
                elapsed += TICK;
                self.site.reconcile(self.now);
            }
            return None;
        }
        if let Some(reachable) = step.get("reachable").and_then(Value::as_bool) {
            self.site.driver_mut().set_reachable(reachable);
            return None;
        }
        if let Some(kind) = step.get("completeTask").and_then(Value::as_str) {
            let Some(task) = self.task_of(kind, None) else {
                return Some(Err(format!("no open {kind} task")));
            };
            return Some(self.site.complete_task(&task).map_err(|e| e.to_string()));
        }
        for action in ["pause", "resume", "cancel"] {
            if let Some(a) = step.get(action) {
                let (job, by) = (text(a, "job"), actor(text(a, "by")));
                let result = match action {
                    "pause" => self.site.pause(job, by),
                    "resume" => self.site.resume(job, by),
                    _ => self.site.cancel(job, by),
                };
                return Some(result.map_err(|e| e.to_string()));
            }
        }
        if let Some(r) = step.get("resolveInterruption") {
            let Some(task) = self.task_of("ResolveInterruption", Some(text(r, "job"))) else {
                return Some(Err("no open ResolveInterruption task".into()));
            };
            let choice = match text(r, "choice") {
                "Resume" => Interruption::Resume,
                "Cancel" => Interruption::Cancel,
                _ => Interruption::Fail,
            };
            return Some(
                self.site
                    .resolve_interruption(&task, choice, actor(text(r, "by")))
                    .map_err(|e| e.to_string()),
            );
        }
        if let Some(r) = step.get("resolveUnknown") {
            let resolution = match text(r, "resolution") {
                "NoPhysicalEffect" => Resolution::NoPhysicalEffect,
                "Succeeded" => Resolution::Succeeded,
                "Failed" => Resolution::Failed,
                _ => Resolution::Cancelled,
            };
            return Some(
                self.site
                    .resolve_unknown(text(r, "job"), resolution)
                    .map_err(|e| e.to_string()),
            );
        }
        if let Some(c) = step.get("check") {
            self.check(c);
            return None;
        }
        panic!("{}: unknown step {step}", self.id);
    }

    fn check(&self, c: &Value) {
        let id = &self.id;
        if let Some(j) = c.get("job") {
            let name = text(j, "name");
            let job = self
                .site
                .job(name)
                .unwrap_or_else(|| panic!("{id}: no job {name}"));
            assert_eq!(
                format!("{:?}", job.status.phase),
                text(j, "phase"),
                "{id}: phase of {name} at {}s",
                self.now
            );
            if let Some(n) = j.get("attempts").and_then(Value::as_u64) {
                assert_eq!(
                    job.status.attempts.len() as u64,
                    n,
                    "{id}: attempts of {name}"
                );
            }
            if let Some(source) = j.get("pauseSource").and_then(Value::as_str) {
                let seen = job.status.pause.as_ref().map(|p| format!("{:?}", p.source));
                assert_eq!(
                    seen.as_deref(),
                    Some(source),
                    "{id}: pause source of {name}"
                );
            }
        }
        if let Some(n) = c.get("physicalStarts").and_then(Value::as_u64) {
            assert_eq!(
                u64::from(self.site.driver().physical_starts()),
                n,
                "{id}: physical starts"
            );
        }
        if let Some(kinds) = c.get("openTasks").and_then(Value::as_array) {
            let mut want: Vec<&str> = kinds.iter().map(|k| k.as_str().expect("kind")).collect();
            let mut seen: Vec<String> = self
                .site
                .open_tasks()
                .map(|t| format!("{:?}", t.kind))
                .collect();
            want.sort_unstable();
            seen.sort_unstable();
            assert_eq!(seen, want, "{id}: open tasks");
        }
        if let Some(conditions) = c.get("conditions").and_then(Value::as_object) {
            for (kind, value) in conditions {
                let seen = self.site.machine().status.conditions.get(kind);
                assert_eq!(
                    seen,
                    status(value.as_str().expect("status")),
                    "{id}: condition {kind}"
                );
            }
        }
        if let Some(held) = c.get("leaseHeld").and_then(Value::as_bool) {
            assert_eq!(
                self.site.machine().status.lease.is_some(),
                held,
                "{id}: lease"
            );
        }
        for name in c
            .get("absent")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = name.as_str().expect("name");
            assert!(
                self.site.job(name).is_none(),
                "{id}: {name} must not be held"
            );
        }
    }
}

fn expected(step: &Value) -> Option<Result<(), Option<String>>> {
    match step.get("expect")? {
        Value::String(s) if s == "ok" || s == "accepted" => Some(Ok(())),
        Value::String(s) if s == "refused" => Some(Err(None)),
        Value::Object(o) => Some(Err(o["rejected"].as_str().map(str::to_owned))),
        other => panic!("unknown expectation {other}"),
    }
}

fn run_scenario(path: &Path) {
    let scenario: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("read")).expect("json");
    let mut run = Run::new(&scenario);
    for (index, step) in scenario["steps"]
        .as_array()
        .expect("steps")
        .iter()
        .enumerate()
    {
        let result = run.step(step);
        let Some(want) = expected(step) else { continue };
        let got = result.unwrap_or_else(|| panic!("{}: step {index} cannot be refused", run.id));
        match (want, got) {
            (Ok(()), Ok(())) | (Err(None), Err(_)) => {}
            (Err(Some(reason)), Err(seen)) => assert_eq!(seen, reason, "{}: step {index}", run.id),
            (want, got) => panic!("{}: step {index}: expected {want:?}, got {got:?}", run.id),
        }
    }
}

#[test]
fn passes_every_agent_scenario_of_the_conformance_suite() {
    let mut paths: Vec<PathBuf> = fs::read_dir(suite())
        .expect("the suite is present")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    assert!(paths.len() >= 10, "the suite looks incomplete");
    let mut failures = Vec::new();
    for path in &paths {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if let Err(panic) = std::panic::catch_unwind(|| run_scenario(path)) {
            let message = panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                .unwrap_or_default();
            failures.push(format!("{name}: {message}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {} scenarios failed:\n{}",
        failures.len(),
        paths.len(),
        failures.join("\n")
    );
}
