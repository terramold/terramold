//! An agent drives a simulated machine through an adapter, over a network
//! that can drop.

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::Value;
use terramold_adapter::claim::Claim;
use terramold_adapter::{Adapter, AdapterInfo, Request};
use terramold_agent::{AgentConfig, Site};
use terramold_driver::Driver;
use terramold_driver_adapter::{AdapterDriver, ConnectError, claim};
use terramold_driver_http::{Transport, TransportError};
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Input, Job, JobPhase, Machine, digest};

const KEY: &str = "0123456789abcdef0123456789abcdef";
const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";

type Shared = Rc<RefCell<Adapter<SimulatedMachine>>>;

/// Hands requests straight to the adapter, unless the network is down.
struct Loopback {
    adapter: Shared,
    up: Rc<RefCell<bool>>,
    key: Option<String>,
}

impl Loopback {
    fn send(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        if !*self.up.borrow() {
            return Err(TransportError::NoAnswer("network down".into()));
        }
        let mut all: Vec<(String, String)> = headers
            .iter()
            .map(|(n, v)| (n.to_lowercase(), (*v).to_owned()))
            .collect();
        if let Some(k) = &self.key {
            all.push(("x-api-key".into(), k.clone()));
        }
        let request = Request {
            method: method.into(),
            path: path.into(),
            headers: all,
            body: body.to_vec(),
        };
        let response = self.adapter.borrow_mut().handle(&request, 0.0);
        if (200..300).contains(&response.status) {
            Ok(response.body)
        } else {
            let message = serde_json::from_slice::<Value>(&response.body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or_default();
            Err(TransportError::Status {
                code: response.status,
                message,
            })
        }
    }
}

impl Transport for Loopback {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        self.send("GET", path, &[], b"")
    }
    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        self.send("POST", path, &[], body.to_string().as_bytes())
    }
    fn upload(
        &mut self,
        _: &str,
        _: &[(&str, &str)],
        _: &str,
        _: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        unreachable!("the adapter takes inputs with PUT")
    }
    fn put(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.send("PUT", path, headers, bytes)
    }
}

struct World {
    adapter: Shared,
    up: Rc<RefCell<bool>>,
    site: Site<AdapterDriver<Loopback>>,
    now: f64,
}

impl World {
    fn new() -> Self {
        let info = AdapterInfo {
            serial: "tma-01-7f3c".into(),
            version: "0.1.0".into(),
            firmware: None,
        };
        let sim = SimulatedMachine::new(SimConfig {
            attempt_duration: 100.0,
            faults: vec![],
        });
        let adapter: Shared = Rc::new(RefCell::new(Adapter::new(info, sim, Claim::default())));
        let up = Rc::new(RefCell::new(true));
        let mut anonymous = Loopback {
            adapter: adapter.clone(),
            up: up.clone(),
            key: None,
        };
        assert_eq!(
            claim(&mut anonymous, KEY),
            Err(ConnectError::PressTheButton)
        );
        adapter.borrow_mut().press_button(0.0);
        claim(&mut anonymous, KEY).unwrap();

        let transport = Loopback {
            adapter: adapter.clone(),
            up: up.clone(),
            key: Some(KEY.into()),
        };
        let driver = AdapterDriver::connect(transport).unwrap();
        assert_eq!(driver.describe().driver_type, "adapter/simulator");

        let mut machine = Machine::new("router-1");
        machine.unattended = true;
        machine.fdm_limits = Some(FdmLimits {
            max_nozzle_temperature: 260.0,
            max_bed_temperature: 100.0,
        });
        machine
            .status
            .conditions
            .set("BuildPlateClear", ConditionStatus::True);
        let mut site = Site::new(
            machine,
            driver,
            AgentConfig {
                start_timeout: 30.0,
            },
        );
        site.add_input("mem://part.gcode", GCODE.to_vec());
        Self {
            adapter,
            up,
            site,
            now: 0.0,
        }
    }

    fn run(&mut self, seconds: f64) {
        let mut t = 0.0;
        while t < seconds {
            self.adapter.borrow_mut().driver_mut().advance(5.0);
            self.now += 5.0;
            t += 5.0;
            self.site.reconcile(self.now);
        }
    }

    fn phase(&self) -> JobPhase {
        self.site.job("bracket").unwrap().status.phase
    }
}

fn job() -> Job {
    Job::new(
        "bracket",
        "fdm",
        Input::new(
            "toolpath",
            "mem://part.gcode",
            &digest::sha256(GCODE),
            "text/x-gcode",
        ),
    )
}

#[test]
fn runs_a_job_through_the_adapter() {
    let mut w = World::new();
    w.site.submit(job()).unwrap();
    w.run(10.0);
    assert_eq!(w.phase(), JobPhase::Running);
    w.run(110.0);
    assert_eq!(w.phase(), JobPhase::Succeeded);
    assert_eq!(w.adapter.borrow_mut().driver_mut().physical_starts(), 1);
}

#[test]
fn a_dropped_network_does_not_stop_the_machine() {
    let mut w = World::new();
    w.site.submit(job()).unwrap();
    w.run(20.0);
    *w.up.borrow_mut() = false;
    w.run(30.0);
    assert_eq!(
        w.phase(),
        JobPhase::Unknown,
        "the agent says it does not know"
    );
    *w.up.borrow_mut() = true;
    w.run(10.0);
    assert_eq!(
        w.phase(),
        JobPhase::Running,
        "the agent finds the attempt again"
    );
    w.run(80.0);
    assert_eq!(w.phase(), JobPhase::Succeeded);
    assert_eq!(w.adapter.borrow_mut().driver_mut().physical_starts(), 1);
}
