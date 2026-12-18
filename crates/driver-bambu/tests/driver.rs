//! The Bambu Lab driver against a printer that answers like one in LAN mode.

use std::io::Write;

use serde_json::{Value, json};
use terramold_driver::{AttemptState, Driver, DriverError, StagedInput, StartOutcome};
use terramold_driver_bambu::{BambuConfig, BambuDriver, Link, LinkError, attempt_name};
use terramold_model::fdm::FdmLimits;
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Lease, MachinePhase, digest};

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

fn driver() -> BambuDriver<Printer> {
    let mut printer = Printer::default();
    printer.state("IDLE", "", 0);
    BambuDriver::new(
        printer,
        BambuConfig {
            fdm_limits: Some(FdmLimits {
                max_nozzle_temperature: 300.0,
                max_bed_temperature: 110.0,
            }),
            use_ams: true,
        },
    )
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
fn an_idle_printer_is_idle_and_runs_nothing_of_ours() {
    let mut d = driver();
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert!(seen.attempt.is_none());
}

#[test]
fn a_print_someone_else_started_is_busy_but_not_ours() {
    let mut d = driver();
    d.link_mut().state("RUNNING", "benchy", 40);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Busy);
    assert!(seen.attempt.is_none());
}

#[test]
fn a_project_is_uploaded_under_the_attempt_s_name_and_started_once() {
    let mut d = driver();
    let file = three_mf(PLATE);
    d.stage(&staged(file.clone())).unwrap();

    assert_eq!(d.start(&permit("hinge-1"), "plate"), StartOutcome::Accepted);
    let name = attempt_name(&AttemptId::from("hinge-1"));
    assert_eq!(
        d.link().files,
        [(format!("{name}.gcode.3mf"), file.clone())]
    );
    let request = &d.link().requests[0]["print"];
    assert_eq!(request["command"], "project_file");
    assert_eq!(request["param"], "Metadata/plate_2.gcode");
    assert_eq!(request["url"], format!("ftp:///{name}.gcode.3mf"));
    assert_eq!(request["subtask_name"], name);
    assert_eq!(request["use_ams"], true);
    let md5 = request["md5"].as_str().unwrap();
    assert_eq!(md5.len(), 32);

    assert_eq!(d.start(&permit("hinge-1"), "plate"), StartOutcome::Accepted);
    assert_eq!(d.link().requests.len(), 1, "a start is sent at most once");
}

#[test]
fn our_print_is_followed_to_its_end() {
    let mut d = driver();
    d.stage(&staged(three_mf(PLATE))).unwrap();
    d.start(&permit("hinge-1"), "plate");
    let name = attempt_name(&AttemptId::from("hinge-1"));

    d.link_mut().state("RUNNING", &name, 30);
    let seen = d.observe().unwrap();
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.id, AttemptId::from("hinge-1"));
    assert_eq!(attempt.state, AttemptState::Running);
    assert!((attempt.progress - 0.3).abs() < 1e-9);

    d.link_mut().state("FINISH", &name, 100);
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Idle);
    assert_eq!(seen.attempt.unwrap().state, AttemptState::Succeeded);
}

#[test]
fn a_failed_print_reports_the_printer_s_error() {
    let mut d = driver();
    let name = attempt_name(&AttemptId::from("hinge-1"));
    d.link_mut().report = json!({ "print": {
        "gcode_state": "FAILED", "subtask_name": name, "mc_percent": 12, "print_error": 50348044
    }});
    let attempt = d.observe().unwrap().attempt.unwrap();
    assert_eq!(
        attempt.state,
        AttemptState::Failed {
            reason: "MachineError".into()
        }
    );
}

#[test]
fn a_paused_print_says_why_when_the_printer_does() {
    let mut d = driver();
    let name = attempt_name(&AttemptId::from("hinge-1"));
    d.link_mut().report = json!({ "print": {
        "gcode_state": "PAUSE", "subtask_name": name, "mc_percent": 50, "print_error": 117448706
    }});
    let seen = d.observe().unwrap();
    assert_eq!(seen.phase, MachinePhase::Paused);
    let attempt = seen.attempt.unwrap();
    assert_eq!(attempt.state, AttemptState::Paused);
    assert_eq!(
        attempt.pause_reason.as_deref(),
        Some("PrinterError 0700-2002")
    );
}

#[test]
fn a_busy_printer_refuses_a_new_start() {
    let mut d = driver();
    d.stage(&staged(three_mf(PLATE))).unwrap();
    d.link_mut().state("RUNNING", "benchy", 10);
    assert_eq!(
        d.start(&permit("hinge-1"), "plate"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
    assert!(d.link().files.is_empty());
}

#[test]
fn a_failed_upload_starts_nothing() {
    let mut d = driver();
    d.stage(&staged(three_mf(PLATE))).unwrap();
    d.link_mut().refuse_upload = true;
    assert!(matches!(
        d.start(&permit("hinge-1"), "plate"),
        StartOutcome::Rejected { .. }
    ));
    assert!(d.link().requests.is_empty());
}

#[test]
fn a_start_that_may_have_reached_the_printer_is_indeterminate() {
    let mut d = driver();
    d.stage(&staged(three_mf(PLATE))).unwrap();
    d.link_mut().lose_requests = true;
    assert_eq!(
        d.start(&permit("hinge-1"), "plate"),
        StartOutcome::Indeterminate
    );
}

#[test]
fn a_project_over_the_limits_is_refused() {
    let mut d = driver();
    let hot = three_mf("M104 S350\nG28\n");
    assert!(matches!(
        d.stage(&staged(hot)),
        Err(DriverError::Refused(reason)) if reason.starts_with("LimitExceeded")
    ));
}

#[test]
fn a_file_that_is_not_a_project_is_refused() {
    let mut d = driver();
    let err = d.stage(&staged(PLATE.as_bytes().to_vec())).unwrap_err();
    assert!(matches!(err, DriverError::Refused(reason) if reason.contains("3mf")));
}

#[test]
fn a_file_that_does_not_match_its_digest_is_refused() {
    let mut d = driver();
    let mut input = staged(three_mf(PLATE));
    input.digest = digest::sha256(b"other");
    assert_eq!(d.stage(&input), Err(DriverError::DigestMismatch));
}

#[test]
fn pause_resume_and_stop_reach_only_our_print() {
    let mut d = driver();
    let ours = AttemptId::from("hinge-1");
    d.link_mut().state("RUNNING", "benchy", 10);
    assert!(
        d.pause(&ours).is_err(),
        "someone else's print is left alone"
    );

    d.link_mut().state("RUNNING", &attempt_name(&ours), 10);
    d.pause(&ours).unwrap();
    d.link_mut().state("PAUSE", &attempt_name(&ours), 10);
    d.resume(&ours).unwrap();
    d.cancel(&ours).unwrap();
    let commands: Vec<&str> = d
        .link()
        .requests
        .iter()
        .map(|r| r["print"]["command"].as_str().unwrap())
        .collect();
    assert_eq!(commands, ["pause", "resume", "stop"]);
}

#[test]
fn an_unreachable_printer_is_reported_as_such() {
    let mut d = driver();
    d.link_mut().offline = true;
    assert_eq!(d.observe(), Err(DriverError::Unreachable));
}
