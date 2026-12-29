//! The workshop: work people send from terramold.com becomes Jobs on the
//! machines of this computer, and the site hears how it goes (ADR 0009).

use std::collections::HashMap;

use serde_json::{Value, json};
use terramold_agent::{AgentConfig, Site};
use terramold_batch::{Batch, BatchItem, BatchPhase, OnFailure, Part, Prepared, Recipe};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Control, Input, JobPhase, Machine, digest};
use terramold_prepare::Registry;
use terramold_prepare::limits::MachineProfile;
use terramold_service::cloud::{Report, Work};
use terramold_service::remote::{Outcome, RemoteCommand, RemoteKind, carry_out};
use terramold_service::work::Files;
use terramold_service::workshop::{Context, Ledger, Port, Station, Workshop};

const GCODE: &[u8] = b"G28\nM104 S210\nG1 X10 Y10 F600\n";
const URI: &str = "https://files.example/bracket.gcode";

struct Store(HashMap<String, Vec<u8>>);

impl Files for Store {
    fn fetch(&self, input: &Input) -> Result<Vec<u8>, String> {
        self.0
            .get(&input.uri)
            .cloned()
            .ok_or_else(|| format!("{} not found", input.uri))
    }
}

/// terramold.com, as the agent sees it.
#[derive(Default)]
struct FakeSite {
    work: Work,
    reports: Vec<Report>,
    updates: Vec<(String, Value)>,
}

impl Port for FakeSite {
    fn report(&mut self, report: &Report) -> Result<(), String> {
        self.reports.push(report.clone());
        Ok(())
    }

    fn work(&mut self) -> Result<Work, String> {
        Ok(self.work.clone())
    }

    fn update_batch(&mut self, name: &str, status: &Value) -> Result<(), String> {
        self.updates.push((name.to_owned(), status.clone()));
        Ok(())
    }
}

impl FakeSite {
    fn last_status(&self, batch: &str) -> &Value {
        &self
            .updates
            .iter()
            .rev()
            .find(|(name, _)| name == batch)
            .expect("the batch status was sent")
            .1
    }
}

fn station(name: &str) -> Station<SimulatedMachine> {
    let mut machine = Machine::new(name);
    machine.unattended = true;
    machine.fdm_limits = Some(FdmLimits {
        max_nozzle_temperature: 260.0,
        max_bed_temperature: 100.0,
    });
    machine
        .status
        .conditions
        .set("BuildPlateClear", ConditionStatus::True);
    let sim = SimulatedMachine::new(SimConfig {
        attempt_duration: 100.0,
        faults: Vec::new(),
    });
    Station::new(
        Site::new(machine, sim, AgentConfig::default()),
        &["fdm"],
        "simulated",
        MachineProfile::default(),
    )
}

fn part(digest: &str) -> Part {
    Part {
        name: "bracket".to_owned(),
        recipes: vec![Recipe {
            name: "ready".to_owned(),
            process: "fdm".to_owned(),
            file: Input::new(
                "ready",
                "https://files.example/bracket.3mf",
                "sha256:aa",
                "model/3mf",
            ),
            preparer: "orcaslicer".to_owned(),
            version: None,
            material_preset: None,
            copies_per_run: 1,
            run_seconds: Some(100.0),
            intent: serde_json::Map::new(),
            machine_bound: Vec::new(),
            prepared: vec![Prepared {
                machine: None,
                labels: [("terramold.com/family".to_owned(), "sim".to_owned())].into(),
                input: Input::new("ready", URI, digest, "text/x-gcode"),
            }],
        }],
    }
}

fn batch(quantity: u32) -> Batch {
    Batch::new("tm-0123456789ab", vec![BatchItem::new("bracket", quantity)])
}

struct Harness {
    workshop: Workshop<SimulatedMachine>,
    site: FakeSite,
    files: Store,
    registry: Registry,
    dir: std::path::PathBuf,
    now: f64,
    wall: u64,
}

impl Harness {
    fn new(machines: &[&str]) -> Self {
        let stations = machines
            .iter()
            .map(|m| {
                let mut s = station(m);
                s.candidate = s.candidate.with_label("terramold.com/family", "sim");
                s
            })
            .collect();
        let dir = std::env::temp_dir().join(format!(
            "terramold-workshop-{}-{}",
            machines.join("-"),
            std::process::id()
        ));
        Self {
            workshop: Workshop::new(stations),
            site: FakeSite::default(),
            files: Store(HashMap::from([(URI.to_owned(), GCODE.to_vec())])),
            registry: Registry::default(),
            dir,
            now: 0.0,
            wall: 1_766_000_000,
        }
    }

    fn send(&mut self, batch: Batch, part: Part) {
        self.site.work.batches = vec![batch];
        self.site.work.parts = vec![part];
    }

    fn cycle(&mut self) {
        let context = Context {
            files: &self.files,
            registry: &self.registry,
            work_dir: &self.dir,
        };
        self.workshop
            .cycle(&mut self.site, &context, self.now, self.wall)
            .unwrap();
    }

    /// Lets the machines run for `seconds`, one cycle every 5 seconds.
    fn run(&mut self, seconds: f64) {
        let mut elapsed = 0.0;
        while elapsed < seconds {
            for station in self.workshop.stations_mut() {
                station.site.driver_mut().advance(5.0);
            }
            self.now += 5.0;
            self.wall += 5;
            elapsed += 5.0;
            self.cycle();
        }
    }

    /// A person clears every plate on terramold.com.
    fn clear_plates(&mut self) {
        let report = self.site.reports.last().expect("a report was sent");
        self.site.work.done_tasks = report.tasks.iter().map(|t| t.key.clone()).collect();
    }

    fn batch(&self) -> &Batch {
        self.workshop
            .batch("tm-0123456789ab")
            .expect("the batch is known")
    }
}

fn sum() -> String {
    digest::sha256(GCODE)
}

#[test]
fn copies_go_one_job_at_a_time_to_each_machine() {
    let mut h = Harness::new(&["a", "b"]);
    h.send(batch(3), part(&sum()));
    h.cycle();

    let running: Vec<(String, usize)> = h
        .workshop
        .stations()
        .iter()
        .map(|s| (s.name().to_owned(), s.site.jobs().count()))
        .collect();
    assert_eq!(running, [("a".to_owned(), 1), ("b".to_owned(), 1)]);
    assert_eq!(h.batch().status.phase, BatchPhase::Running);
    assert_eq!(h.site.last_status("tm-0123456789ab")["phase"], "Running");
}

#[test]
fn the_site_sees_each_machine_and_what_it_makes() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(50.0);

    let report = h.site.reports.last().unwrap();
    assert_eq!(report.machines.len(), 1);
    let machine = &report.machines[0];
    assert_eq!(machine.key, "a");
    assert_eq!(machine.process, "fdm");
    assert_eq!(machine.driver, "simulated");
    assert_eq!(machine.state, "busy");
    let job = machine.job.as_ref().expect("the running job is shown");
    assert_eq!(job.title, "bracket");
    assert!(
        job.progress > 0.0 && job.progress < 100.0,
        "{}",
        job.progress
    );
}

#[test]
fn a_batch_ends_once_every_copy_is_made_and_the_plates_are_cleared() {
    let mut h = Harness::new(&["a", "b"]);
    h.send(batch(3), part(&sum()));
    h.cycle();
    h.run(120.0);

    let report = h.site.reports.last().unwrap();
    assert_eq!(report.tasks.len(), 2, "both plates must be cleared");
    assert!(report.tasks.iter().all(|t| !t.text.is_empty()));
    assert_eq!(h.batch().status.items[0].made, 2);

    h.clear_plates();
    h.run(120.0);
    h.clear_plates();
    h.run(10.0);

    assert_eq!(h.batch().status.items[0].made, 3);
    assert_eq!(h.batch().status.phase, BatchPhase::Succeeded);
    let status = h.site.last_status("tm-0123456789ab");
    assert_eq!(status["phase"], "Succeeded");
    assert!(status["completionTime"].is_string());
}

#[test]
fn the_same_batch_sent_again_is_not_made_twice() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.cycle();
    h.run(20.0);

    assert_eq!(h.batch().status.jobs.len(), 1);
    assert_eq!(h.workshop.stations()[0].site.jobs().count(), 1);
}

#[test]
fn a_status_is_sent_only_when_it_changes() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    let sent = h.site.updates.len();
    h.run(20.0);
    assert_eq!(h.site.updates.len(), sent);
}

#[test]
fn a_paused_batch_holds_the_jobs_that_have_not_started() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(2), part(&sum()));
    h.cycle();
    let mut paused = batch(2);
    paused.control = Control::Pause;
    h.site.work.batches = vec![paused];
    h.run(120.0);
    h.clear_plates();
    h.run(60.0);

    assert_eq!(h.batch().status.items[0].made, 1);
    assert_eq!(
        h.workshop.stations()[0].site.jobs().count(),
        1,
        "the second job waits"
    );
    assert_eq!(h.batch().status.phase, BatchPhase::Paused);

    h.site.work.batches = vec![batch(2)];
    h.run(10.0);
    assert_eq!(h.workshop.stations()[0].site.jobs().count(), 2);
}

#[test]
fn a_cancelled_batch_withdraws_the_jobs_that_have_not_started() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(3), part(&sum()));
    h.cycle();
    h.site.work.cancel = vec!["tm-0123456789ab".to_owned()];
    h.run(10.0);

    let status = h.site.last_status("tm-0123456789ab");
    assert_eq!(status["phase"], "Cancelled");
    assert_eq!(status["items"][0]["running"], 1, "the started job goes on");
    assert_eq!(status["jobs"].as_array().unwrap().len(), 1);
}

#[test]
fn a_file_that_does_not_match_its_digest_fails_the_batch() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(2), part(&digest::sha256(b"something else")));
    h.cycle();
    h.cycle();

    assert_eq!(h.workshop.stations()[0].site.jobs().count(), 0);
    let status = h.site.last_status("tm-0123456789ab");
    assert_eq!(status["phase"], "Failed");
    assert!(
        status["message"].as_str().unwrap().contains("digest"),
        "{status}"
    );
    assert!(status["completionTime"].is_string());
}

#[test]
fn a_part_no_machine_can_make_fails_with_a_reason() {
    let mut h = Harness::new(&["a"]);
    let mut p = part(&sum());
    p.recipes[0].process = "laser".to_owned();
    h.send(batch(1), p);
    h.cycle();

    let status = h.site.last_status("tm-0123456789ab");
    assert_eq!(status["phase"], "Failed");
    assert!(
        status["message"].as_str().unwrap().contains("laser"),
        "{status}"
    );
}

#[test]
fn a_restart_never_sends_a_job_twice() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(2), part(&sum()));
    h.cycle();
    let ledger: Ledger = serde_json::from_value(json!(h.workshop.ledger())).unwrap();

    // The agent restarts: its machines are new, the ledger is read back.
    let mut fresh = Harness::new(&["a"]);
    fresh.workshop = Workshop::restore(vec![station_with_label("a")], ledger);
    fresh.send(batch(2), part(&sum()));
    fresh.cycle();

    let b = fresh.batch();
    assert_eq!(
        b.status.items[0].failed, 1,
        "the job that was running is not trusted"
    );
    assert_eq!(b.status.items[0].running, 2, "both copies are placed again");
    assert_eq!(b.status.jobs.len(), 4, "names are never reused");
    assert_eq!(fresh.workshop.stations()[0].site.jobs().count(), 1);
    assert_eq!(b.on_failure, OnFailure::Replace);
}

fn station_with_label(name: &str) -> Station<SimulatedMachine> {
    let mut s = station(name);
    s.candidate = s.candidate.with_label("terramold.com/family", "sim");
    s
}

#[test]
fn the_ledger_survives_on_disk() {
    use terramold_service::workshop::{load_ledger, save_ledger};
    let path = std::env::temp_dir().join(format!(
        "terramold-ledger-{}/state.json",
        std::process::id()
    ));
    assert!(
        load_ledger(&path).unwrap().batches.is_empty(),
        "no file means nothing placed"
    );

    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    save_ledger(&path, h.workshop.ledger()).unwrap();

    let back = load_ledger(&path).unwrap();
    assert_eq!(back.sent.len(), 1);
    assert!(back.batches.contains_key("tm-0123456789ab"));
}

fn command(kind: RemoteKind, machine: &str, job: Option<&str>) -> RemoteCommand {
    RemoteCommand {
        id: "0193f2a0-5b7e-7c3d-9a41-00000000000c".to_owned(),
        kind,
        machine: machine.to_owned(),
        job: job.map(str::to_owned),
    }
}

fn running_job(h: &Harness) -> String {
    h.workshop.stations()[0]
        .site
        .jobs()
        .find(|j| !j.status.phase.is_terminal())
        .expect("a job runs")
        .name
        .clone()
}

#[test]
fn the_site_sees_the_job_name_and_who_paused_it() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);
    let name = running_job(&h);

    let outcome = carry_out(
        &mut h.workshop,
        &command(RemoteKind::Pause, "a", None),
        true,
    );
    assert_eq!(outcome, Outcome::Done);
    h.run(5.0);

    let job = h.site.reports.last().unwrap().machines[0]
        .job
        .clone()
        .expect("the paused job is shown");
    assert_eq!(job.name.as_deref(), Some(name.as_str()));
    assert_eq!(job.pause.as_deref(), Some("requester"));
}

#[test]
fn a_person_far_away_pauses_and_resumes_a_job() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);
    let name = running_job(&h);

    let pause = command(RemoteKind::Pause, "a", Some(&name));
    assert_eq!(carry_out(&mut h.workshop, &pause, true), Outcome::Done);
    h.run(5.0);
    assert_eq!(h.site.reports.last().unwrap().machines[0].state, "paused");

    let resume = command(RemoteKind::Resume, "a", Some(&name));
    assert_eq!(carry_out(&mut h.workshop, &resume, true), Outcome::Done);
    h.run(5.0);
    assert_eq!(h.site.reports.last().unwrap().machines[0].state, "busy");
}

#[test]
fn a_person_far_away_cancels_a_job() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);
    let name = running_job(&h);

    let cancel = command(RemoteKind::Cancel, "a", None);
    assert_eq!(carry_out(&mut h.workshop, &cancel, true), Outcome::Done);
    h.run(10.0);
    let job = h.workshop.stations()[0]
        .site
        .job(&name)
        .expect("the job is known");
    assert_eq!(job.status.phase, JobPhase::Cancelled);
}

#[test]
fn remote_control_turned_off_here_refuses_everything() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);

    let outcome = carry_out(
        &mut h.workshop,
        &command(RemoteKind::Cancel, "a", None),
        false,
    );
    assert!(
        matches!(outcome, Outcome::Refused(ref m) if m.contains("turned off")),
        "{outcome:?}"
    );
    assert!(
        h.workshop.stations()[0]
            .site
            .jobs()
            .any(|j| !j.status.phase.is_terminal()),
        "the job still runs"
    );
}

#[test]
fn a_command_for_another_job_or_machine_is_refused() {
    let mut h = Harness::new(&["a"]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);

    let stale = command(RemoteKind::Cancel, "a", Some("tm-0123456789ab-old"));
    assert!(matches!(
        carry_out(&mut h.workshop, &stale, true),
        Outcome::Refused(_)
    ));
    let nowhere = command(RemoteKind::Pause, "zz", None);
    assert!(matches!(
        carry_out(&mut h.workshop, &nowhere, true),
        Outcome::Refused(_)
    ));
    let mut idle = Harness::new(&["b"]);
    let nothing = command(RemoteKind::Pause, "b", None);
    assert!(matches!(
        carry_out(&mut idle.workshop, &nothing, true),
        Outcome::Refused(_)
    ));
}

#[test]
fn a_pause_the_machine_made_is_not_resumed_from_far_away() {
    let mut h = Harness::new(&["a"]);
    // The machine pauses on its own at a fifth, as after a filament runout.
    let mut interrupted = station("a");
    interrupted.site = Site::new(
        interrupted.site.machine().clone(),
        SimulatedMachine::new(SimConfig {
            attempt_duration: 100.0,
            faults: vec![Fault::Interrupt {
                start: 1,
                at_fraction: 0.2,
                reason: Some("MaterialRunout".to_owned()),
            }],
        }),
        AgentConfig::default(),
    );
    interrupted.candidate = interrupted
        .candidate
        .with_label("terramold.com/family", "sim");
    h.workshop = Workshop::new(vec![interrupted]);
    h.send(batch(1), part(&sum()));
    h.cycle();
    h.run(10.0);
    let name = running_job(&h);
    h.run(30.0);
    assert_eq!(h.site.reports.last().unwrap().machines[0].state, "paused");

    let resume = command(RemoteKind::Resume, "a", Some(&name));
    let outcome = carry_out(&mut h.workshop, &resume, true);
    assert!(
        matches!(outcome, Outcome::Refused(ref m) if m.contains("someone")),
        "{outcome:?}"
    );
}
