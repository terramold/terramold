//! Printing on a Bambu Lab printer through Bambu Connect, Bambu's own
//! hand-off app, which needs no Developer Mode.

use std::io::Write;
use std::path::PathBuf;

use serde_json::{Value, json};
use terramold_driver::{Driver, DriverError, StagedInput, StartConfirmation, StartOutcome};
use terramold_driver_bambu::connect::{ConnectConfig, ConnectDriver, Launcher, import_url};
use terramold_driver_bambu::{Link, LinkError, attempt_name};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

/// A printer: what it last reported, what it was asked, what it holds.
#[derive(Default)]
struct Printer {
    report: Value,
    requests: Vec<Value>,
    files: Vec<(String, Vec<u8>)>,
    offline: bool,
    refuse_upload: bool,
    lose_requests: bool,
}

impl Link for Printer {
    fn report(&mut self) -> Result<Value, LinkError> {
        if self.offline {
            return Err(LinkError::Unreachable("no answer".into()));
        }
        Ok(self.report.clone())
    }

    fn request(&mut self, payload: &Value) -> Result<(), LinkError> {
        if self.offline {
            return Err(LinkError::NotDelivered("no answer".into()));
        }
        if self.lose_requests {
            return Err(LinkError::Lost("connection dropped".into()));
        }
        self.requests.push(payload.clone());
        Ok(())
    }

    fn upload(&mut self, name: &str, bytes: &[u8]) -> Result<(), LinkError> {
        if self.refuse_upload {
            return Err(LinkError::NotDelivered("upload refused".into()));
        }
        self.files.push((name.to_owned(), bytes.to_vec()));
        Ok(())
    }
}

impl Printer {
    fn state(&mut self, gcode_state: &str, subtask: &str, percent: u32) {
        self.report = json!({ "print": {
            "gcode_state": gcode_state,
            "subtask_name": subtask,
            "mc_percent": percent,
            "print_error": 0
        }});
    }
}

const PLATE: &str = "M140 S60\nM104 S220\nG28\nG1 X10 Y10\n";

fn three_mf(gcode: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("3D/3dmodel.model", options).unwrap();
        zip.write_all(b"<model/>").unwrap();
        zip.start_file("Metadata/plate_2.gcode", options).unwrap();
        zip.write_all(gcode.as_bytes()).unwrap();
        zip.finish().unwrap();
    }
    buffer.into_inner()
}

fn staged(bytes: Vec<u8>) -> StagedInput {
    StagedInput {
        name: "plate".into(),
        digest: digest::sha256(&bytes),
        bytes,
    }
}

/// Records the links it is asked to open.
#[derive(Default)]
struct Opened(Vec<String>, bool);

impl Launcher for Opened {
    fn open(&mut self, url: &str) -> Result<(), String> {
        if self.1 {
            return Err("Bambu Connect is not installed".into());
        }
        self.0.push(url.to_owned());
        Ok(())
    }
}

fn inbox(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "terramold-bambu-connect-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn config(test: &str) -> ConnectConfig {
    ConnectConfig {
        fdm_limits: Some(FdmLimits {
            max_nozzle_temperature: 300.0,
            max_bed_temperature: 110.0,
        }),
        inbox: inbox(test),
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/p1s".into(),
        job: "hinge".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "hinge",
        "p1s",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

#[test]
fn the_link_is_the_one_bambu_documents() {
    assert_eq!(
        import_url("/tmp/cube.gcode.3mf", "Cube"),
        "bambu-connect://import-file?path=%2Ftmp%2Fcube.gcode.3mf&name=Cube&version=1.0.0"
    );
}

#[test]
fn describes_a_hand_off_a_person_confirms() {
    let d =
        ConnectDriver::<Printer, _>::new(Opened::default(), None, config("describe")).describe();
    assert_eq!(d.driver_type, "bambu-connect");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.start_confirmation, StartConfirmation::Unconfirmed);
    assert!(!d.idempotent_start);
}

#[test]
fn a_start_saves_the_project_and_hands_it_to_bambu_connect() {
    let cfg = config("start");
    let dir = cfg.inbox.clone();
    let mut d = ConnectDriver::<Printer, _>::new(Opened::default(), None, cfg);
    d.stage(&staged(three_mf(PLATE))).unwrap();
    assert_eq!(
        d.start(&permit("a/1"), "plate"),
        StartOutcome::Indeterminate
    );
    let name = attempt_name(&AttemptId::from("a/1"));
    let file = dir.join(format!("{name}.gcode.3mf"));
    assert_eq!(std::fs::read(&file).unwrap(), three_mf(PLATE));
    assert_eq!(
        d.launcher().0,
        vec![import_url(&file.to_string_lossy(), &name)]
    );
    // Asking again for the same attempt opens nothing more.
    assert_eq!(
        d.start(&permit("a/1"), "plate"),
        StartOutcome::Indeterminate
    );
    assert_eq!(d.launcher().0.len(), 1);
}

#[test]
fn projects_beyond_the_limits_or_not_projects_are_refused() {
    let mut d = ConnectDriver::<Printer, _>::new(Opened::default(), None, config("limits"));
    assert!(matches!(
        d.stage(&staged(three_mf("M104 S350\n"))),
        Err(DriverError::Refused(r)) if r.starts_with("LimitExceeded")
    ));
    assert!(matches!(
        d.stage(&staged(b"G28\n".to_vec())),
        Err(DriverError::Refused(r)) if r.starts_with("InputRejected")
    ));
}

#[test]
fn without_bambu_connect_nothing_starts() {
    let mut d = ConnectDriver::<Printer, _>::new(Opened(Vec::new(), true), None, config("missing"));
    d.stage(&staged(three_mf(PLATE))).unwrap();
    assert_eq!(
        d.start(&permit("a1"), "plate"),
        StartOutcome::Rejected {
            reason: "BambuConnectMissing".into()
        }
    );
}

#[test]
fn a_printer_on_the_network_shows_what_it_prints() {
    let mut printer = Printer::default();
    printer.state("IDLE", "", 0);
    let mut d = ConnectDriver::new(Opened::default(), Some(printer), config("observe"));
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Idle);
    d.stage(&staged(three_mf(PLATE))).unwrap();
    d.start(&permit("a1"), "plate");
    let name = attempt_name(&AttemptId::from("a1"));
    d.observer_mut().unwrap().state("RUNNING", &name, 10);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    assert_eq!(seen.attempt.unwrap().id, AttemptId::from("a1"));
}

#[test]
fn a_busy_printer_is_not_handed_another_project() {
    let mut printer = Printer::default();
    printer.state("RUNNING", "benchy", 50);
    let mut d = ConnectDriver::new(Opened::default(), Some(printer), config("busy"));
    d.stage(&staged(three_mf(PLATE))).unwrap();
    assert_eq!(
        d.start(&permit("a1"), "plate"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert!(d.launcher().0.is_empty());
}

#[test]
fn without_a_printer_on_the_network_its_phase_is_unknown() {
    let mut d = ConnectDriver::<Printer, _>::new(Opened::default(), None, config("unknown"));
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Unknown);
}
