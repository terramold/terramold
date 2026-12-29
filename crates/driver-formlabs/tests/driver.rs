//! The Formlabs driver against an in-memory PreFormServer.

use std::path::PathBuf;

use serde_json::{Value, json};
use terramold_driver::{
    Driver, DriverError, Operation, StagedInput, StartConfirmation, StartOutcome,
};
use terramold_driver_formlabs::{FormlabsConfig, FormlabsDriver, Transport, TransportError};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Integration, Lease, MachinePhase, digest};

#[derive(Default)]
struct PreForm {
    status: String,
    loaded: Vec<String>,
    prints: Vec<Value>,
    reachable: bool,
}

impl Transport for PreForm {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        if !self.reachable {
            return Err(TransportError::NotDelivered("refused".into()));
        }
        match path {
            "/devices/Form4-CalmBear/" => Ok(json!({
                "id": "Form4-CalmBear", "product_name": "Form 4",
                "status": self.status, "is_connected": true,
                "connection_type": "WIFI", "ip_address": "10.0.0.9",
            })
            .to_string()
            .into_bytes()),
            _ => Err(TransportError::Status {
                code: 404,
                message: String::new(),
            }),
        }
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        if !self.reachable {
            return Err(TransportError::NotDelivered("refused".into()));
        }
        match path {
            "/load-form/" => {
                let file = body["file"].as_str().unwrap().to_owned();
                assert!(std::path::Path::new(&file).exists(), "{file}");
                self.loaded.push(file);
                Ok(json!({ "id": "scene-1" }).to_string().into_bytes())
            }
            "/scene/scene-1/print/" => {
                self.prints.push(body.clone());
                Ok(json!({ "job_id": "job-77" }).to_string().into_bytes())
            }
            _ => Err(TransportError::Status {
                code: 404,
                message: String::new(),
            }),
        }
    }

    fn upload(
        &mut self,
        _: &str,
        _: &[(&str, &str)],
        _: &str,
        _: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        unimplemented!("not used")
    }
}

fn form() -> Vec<u8> {
    // A .form file is a zip archive.
    let mut bytes = b"PK\x03\x04".to_vec();
    bytes.extend_from_slice(&[0; 26]);
    bytes
}

fn input(bytes: Vec<u8>) -> StagedInput {
    StagedInput {
        name: "scene".into(),
        digest: digest::sha256(&bytes),
        bytes,
    }
}

fn permit(attempt: &str) -> StartPermit {
    let lease = Lease {
        holder: "agent/form4".into(),
        job: "dental".into(),
    };
    StartPermit::authorize(
        Some(&lease),
        "dental",
        "form4",
        &[],
        &Conditions::default(),
        AttemptId::from(attempt),
    )
    .unwrap()
}

fn driver(test: &str) -> FormlabsDriver<PreForm> {
    let inbox: PathBuf =
        std::env::temp_dir().join(format!("terramold-formlabs-{test}-{}", std::process::id()));
    FormlabsDriver::new(
        PreForm {
            status: "IDLE".into(),
            reachable: true,
            ..PreForm::default()
        },
        FormlabsConfig {
            printer: "Form4-CalmBear".into(),
            inbox,
        },
    )
}

#[test]
fn describes_a_queue_hand_off_a_person_confirms_at_the_printer() {
    let d = driver("describe").describe();
    assert_eq!(d.driver_type, "formlabs");
    assert_eq!(d.integration, Integration::Controlled);
    assert_eq!(d.start_confirmation, StartConfirmation::Unconfirmed);
    assert_eq!(
        d.operations,
        vec![Operation::Observe, Operation::Stage, Operation::Start]
    );
}

#[test]
fn the_printer_phase_comes_from_its_device_status() {
    let mut d = driver("phase");
    assert_eq!(d.observe().unwrap().phase, MachinePhase::Idle);
    for (status, phase) in [
        ("PRINTING", MachinePhase::Busy),
        ("PAUSED", MachinePhase::Paused),
        ("ERROR", MachinePhase::Error),
        ("something new", MachinePhase::Unknown),
    ] {
        d.transport_mut().status = status.into();
        assert_eq!(d.observe().unwrap().phase, phase, "{status}");
    }
    d.transport_mut().reachable = false;
    assert_eq!(d.observe(), Err(DriverError::Unreachable));
}

#[test]
fn a_start_loads_the_form_and_sends_it_to_the_printer_queue() {
    let mut d = driver("start");
    d.stage(&input(form())).unwrap();
    assert_eq!(
        d.start(&permit("a/1"), "scene"),
        StartOutcome::Indeterminate
    );
    let preform = d.transport();
    assert_eq!(preform.loaded.len(), 1);
    assert!(preform.loaded[0].ends_with("tm-a~2F1.form"));
    assert_eq!(preform.prints[0]["printer"], "Form4-CalmBear");
    assert_eq!(preform.prints[0]["job_name"], "tm-a~2F1");
    // Never queued twice for the same attempt.
    d.start(&permit("a/1"), "scene");
    assert_eq!(d.transport().prints.len(), 1);
}

#[test]
fn only_form_files_are_taken() {
    let mut d = driver("kind");
    assert!(matches!(
        d.stage(&input(b"solid cube\n".to_vec())),
        Err(DriverError::Refused(r)) if r.starts_with("InputRejected")
    ));
}

#[test]
fn a_busy_printer_gets_nothing_more() {
    let mut d = driver("busy");
    d.stage(&input(form())).unwrap();
    d.transport_mut().status = "PRINTING".into();
    assert_eq!(
        d.start(&permit("a1"), "scene"),
        StartOutcome::Rejected {
            reason: "MachineBusy".into()
        }
    );
}
