//! The workshop against a running terramold.com API, with a simulated
//! printer. Ignored by default; run it with
//!
//! ```text
//! TERRAMOLD_LIVE_API=http://127.0.0.1:8800 \
//! TERRAMOLD_LIVE_CREDENTIAL=/path/to/credential.json \
//! TERRAMOLD_LIVE_USER_TOKEN=... TERRAMOLD_LIVE_BATCH=tm-0123456789ab \
//! cargo test -p terramold-service --test live -- --ignored
//! ```
//!
//! The batch must ask the paired site for copies of a G-code file whose
//! recipe file URI is `https://files.example/live.gcode` and whose digest
//! is that of [`GCODE`].

use std::collections::HashMap;
use std::path::PathBuf;

use terramold_agent::{AgentConfig, Site};
use terramold_batch::BatchPhase;
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Input, Machine};
use terramold_prepare::limits::MachineProfile;
use terramold_prepare::{GcodePreparer, Registry};
use terramold_service::cloud::{Cloud, HttpJson};
use terramold_service::pair::{self, HttpForm};
use terramold_service::work::Files;
use terramold_service::workshop::{Context, Station, Workshop};

/// The file the batch prints.
pub const GCODE: &[u8] = b"G28\nM104 S210\nG1 X10 Y10 F600\n";

struct Store(HashMap<String, Vec<u8>>);

impl Files for Store {
    fn fetch(&self, input: &Input) -> Result<Vec<u8>, String> {
        self.0
            .get(&input.uri)
            .cloned()
            .ok_or_else(|| format!("{} not found", input.uri))
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"))
}

#[test]
#[ignore = "needs a running API; see the module documentation"]
fn a_batch_from_the_site_is_made_on_a_simulated_printer() {
    let api = env("TERRAMOLD_LIVE_API");
    let credential_path = PathBuf::from(env("TERRAMOLD_LIVE_CREDENTIAL"));
    let user = env("TERRAMOLD_LIVE_USER_TOKEN");
    let batch = env("TERRAMOLD_LIVE_BATCH");
    let credential = pair::load(&credential_path).unwrap().expect("paired");
    let site_id = credential.site_id.clone();

    let mut machine = Machine::new("sim-1");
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
        attempt_duration: 20.0,
        faults: Vec::new(),
    });
    let station = Station::new(
        Site::new(machine, sim, AgentConfig::default()),
        &["fdm"],
        "simulated",
        MachineProfile::default(),
    );
    let mut workshop = Workshop::new(vec![station]);

    let (http, form) = (HttpJson::default(), HttpForm::default());
    let mut cloud = Cloud::new(&http, &form, &api, credential, credential_path);
    let files = Store(HashMap::from([(
        "https://files.example/live.gcode".to_owned(),
        GCODE.to_vec(),
    )]));
    let mut registry = Registry::default();
    registry.add(Box::new(GcodePreparer));
    let work_dir = std::env::temp_dir().join(format!("terramold-live-{}", std::process::id()));
    let context = Context {
        files: &files,
        registry: &registry,
        work_dir: &work_dir,
    };
    let agent = ureq::Agent::new_with_defaults();

    let mut now = 0.0;
    for _ in 0..200 {
        for s in workshop.stations_mut() {
            s.site.driver_mut().advance(5.0);
        }
        now += 5.0;
        workshop
            .cycle(&mut cloud, &context, now, 1_766_000_000 + now as u64)
            .unwrap();
        // A person clears the plate on terramold.com.
        for task in workshop.report().tasks {
            agent
                .post(format!(
                    "{api}/v1/terramold/me/workshop/sites/{site_id}/tasks/{}/done",
                    task.key
                ))
                .header("Authorization", format!("Bearer {user}"))
                .send_empty()
                .unwrap();
        }
        if workshop
            .batch(&batch)
            .is_some_and(|b| b.status.phase == BatchPhase::Succeeded)
        {
            // One more cycle sends the final status.
            workshop
                .cycle(&mut cloud, &context, now + 5.0, 1_766_000_000 + now as u64)
                .unwrap();
            return;
        }
    }
    panic!(
        "the batch did not finish: {:?}",
        workshop.batch(&batch).map(|b| &b.status)
    );
}
