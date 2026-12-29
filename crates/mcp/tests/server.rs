//! An AI agent drives a simulated site through the MCP server.

use serde_json::{Value, json};
use terramold_agent::{AgentConfig, Site};
use terramold_driver_sim::{Fault, SimConfig, SimulatedMachine};
use terramold_mcp::Server;
use terramold_mcp::policy::{Decision, Policy, Principal, Role};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Machine, digest};

const GCODE: &[u8] = b"M140 S60\nM109 S215\nG28\nG1 X10\n";
const DURATION: f64 = 100.0;

struct Harness {
    server: Server<SimulatedMachine>,
    now: f64,
    next_id: u64,
}

impl Harness {
    fn new(policy: Policy) -> Self {
        Self::with_faults(policy, vec![])
    }

    fn with_faults(policy: Policy, faults: Vec<Fault>) -> Self {
        let mut machine = Machine::new("printer-1");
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
            attempt_duration: DURATION,
            faults,
        });
        let mut site = Site::new(machine, sim, AgentConfig::default());
        site.add_input("mem://part.gcode", GCODE.to_vec());
        let principal = Principal::automated("assistant", &[Role::Observer, Role::Requester]);
        let mut server = Server::new(principal, policy);
        server.add_site(site);
        Self {
            server,
            now: 0.0,
            next_id: 0,
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let message =
            json!({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params});
        let reply = self
            .server
            .handle(&message.to_string())
            .expect("a request gets a response");
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], self.next_id);
        reply
    }

    /// Calls a tool and returns its structured result and whether it failed.
    fn call(&mut self, tool: &str, arguments: Value) -> (Value, bool) {
        let reply = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let result = &reply["result"];
        assert!(reply.get("error").is_none(), "{reply}");
        let text = result["content"][0]["text"].as_str().unwrap();
        let from_text: Value = serde_json::from_str(text).unwrap();
        assert_eq!(from_text, result["structuredContent"]);
        (
            result["structuredContent"].clone(),
            result["isError"].as_bool().unwrap(),
        )
    }

    fn run(&mut self, seconds: f64) {
        let mut elapsed = 0.0;
        while elapsed < seconds {
            for site in self.server.sites_mut() {
                site.driver_mut().advance(5.0);
            }
            self.now += 5.0;
            elapsed += 5.0;
            self.server.tick(self.now);
        }
    }

    fn job_phase(&mut self, name: &str) -> String {
        let (job, failed) = self.call("get_job", json!({"name": name}));
        assert!(!failed, "{job}");
        job["status"]["phase"].as_str().unwrap().to_owned()
    }
}

fn job_args(name: &str) -> Value {
    json!({
        "machine": "printer-1",
        "name": name,
        "process": "fdm",
        "input": {
            "name": "toolpath",
            "uri": "mem://part.gcode",
            "digest": digest::sha256(GCODE),
            "mediaType": "text/x-gcode"
        }
    })
}

#[test]
fn initialize_negotiates_the_protocol_and_offers_tools() {
    let mut h = Harness::new(Policy::default());
    let reply = h.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"}
        }),
    );
    let result = &reply["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert!(result["capabilities"]["tools"].is_object());
    assert_eq!(result["serverInfo"]["name"], "terramold");
    assert!(
        result["instructions"]
            .as_str()
            .unwrap()
            .contains("operator")
    );
}

#[test]
fn initialize_offers_its_latest_version_when_the_client_asks_for_an_unknown_one() {
    let mut h = Harness::new(Policy::default());
    let reply = h.request("initialize", json!({"protocolVersion": "1999-01-01"}));
    assert_eq!(
        reply["result"]["protocolVersion"],
        terramold_mcp::LATEST_PROTOCOL_VERSION
    );
}

#[test]
fn notifications_get_no_response() {
    let mut h = Harness::new(Policy::default());
    let reply = h
        .server
        .handle(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    assert!(reply.is_none());
}

#[test]
fn ping_returns_an_empty_result() {
    let mut h = Harness::new(Policy::default());
    assert_eq!(h.request("ping", json!({}))["result"], json!({}));
}

#[test]
fn malformed_messages_and_unknown_methods_are_json_rpc_errors() {
    let mut h = Harness::new(Policy::default());
    let reply: Value = serde_json::from_str(&h.server.handle("{not json").unwrap()).unwrap();
    assert_eq!(reply["error"]["code"], -32700);
    assert_eq!(reply["id"], Value::Null);

    assert_eq!(
        h.request("no/such/method", json!({}))["error"]["code"],
        -32601
    );
    let reply = h.request(
        "tools/call",
        json!({"name": "no_such_tool", "arguments": {}}),
    );
    assert_eq!(reply["error"]["code"], -32602);
}

#[test]
fn no_tool_can_start_work_directly() {
    let mut h = Harness::new(Policy::default());
    let tools = h.request("tools/list", json!({}))["result"]["tools"].clone();
    let names: Vec<&str> = tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for expected in [
        "list_machines",
        "get_machine",
        "list_jobs",
        "get_job",
        "submit_job",
        "cancel_job",
        "list_operator_tasks",
        "complete_operator_task",
        "resolve_unknown_job",
        "list_approvals",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
    assert!(names.iter().all(|n| !n.contains("start")), "{names:?}");
    for tool in tools.as_array().unwrap() {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
    }
}

#[test]
fn lists_machines_with_their_state() {
    let mut h = Harness::new(Policy::default());
    h.run(5.0);
    let (result, failed) = h.call("list_machines", json!({}));
    assert!(!failed);
    let machine = &result["machines"][0];
    assert_eq!(machine["name"], "printer-1");
    assert_eq!(machine["status"]["phase"], "Idle");
    assert_eq!(machine["status"]["conditions"]["BuildPlateClear"], "True");

    let (one, failed) = h.call("get_machine", json!({"name": "printer-1"}));
    assert!(!failed);
    assert_eq!(&one, machine);
    let (_, failed) = h.call("get_machine", json!({"name": "nope"}));
    assert!(failed);
}

#[test]
fn a_job_submitted_under_an_allowing_policy_runs_through_the_start_permit() {
    let mut h = Harness::new(Policy::allow_all());
    let (result, failed) = h.call("submit_job", job_args("bracket"));
    assert!(!failed, "{result}");
    assert_eq!(result["status"], "accepted");
    assert_eq!(h.job_phase("bracket"), "Pending");

    h.run(5.0);
    assert_eq!(h.job_phase("bracket"), "Running");
    h.run(DURATION + 10.0);
    assert_eq!(h.job_phase("bracket"), "Succeeded");

    let (jobs, _) = h.call("list_jobs", json!({}));
    assert_eq!(jobs["jobs"][0]["name"], "bracket");
    assert_eq!(jobs["jobs"][0]["machine"], "printer-1");
}

#[test]
fn a_request_that_needs_confirmation_waits_for_a_person() {
    let mut h = Harness::new(Policy::default());
    let (result, failed) = h.call("submit_job", job_args("bracket"));
    assert!(!failed, "{result}");
    assert_eq!(result["status"], "awaiting_confirmation");
    let approval = result["approval"].as_str().unwrap().to_owned();
    let (_, missing) = h.call("get_job", json!({"name": "bracket"}));
    assert!(missing, "nothing happens before a person confirms");

    let (approvals, _) = h.call("list_approvals", json!({}));
    assert_eq!(approvals["approvals"][0]["id"], approval.as_str());
    assert_eq!(approvals["approvals"][0]["state"], "Pending");

    h.server.approve(&approval, "grace").unwrap();
    assert_eq!(h.job_phase("bracket"), "Pending");
    let (approvals, _) = h.call("list_approvals", json!({}));
    assert_eq!(approvals["approvals"][0]["state"], "Approved");
    assert!(
        h.server.approve(&approval, "grace").is_err(),
        "approved once"
    );
}

#[test]
fn a_rejected_request_never_happens() {
    let mut h = Harness::new(Policy::default());
    let (result, _) = h.call("submit_job", job_args("bracket"));
    let approval = result["approval"].as_str().unwrap().to_owned();
    h.server.reject(&approval, "grace").unwrap();
    let (_, missing) = h.call("get_job", json!({"name": "bracket"}));
    assert!(missing);
    assert!(h.server.approve(&approval, "grace").is_err());
}

#[test]
fn an_invalid_job_is_reported_as_a_tool_error() {
    let mut h = Harness::new(Policy::allow_all());
    let mut args = job_args("tampered");
    args["input"]["digest"] = json!(digest::sha256(b"other"));
    let (result, failed) = h.call("submit_job", args);
    assert!(failed);
    assert!(
        result["error"].as_str().unwrap().contains("digest"),
        "{result}"
    );

    let (result, failed) = h.call("submit_job", json!({"name": "incomplete"}));
    assert!(failed);
    assert!(result["error"].is_string());
}

#[test]
fn an_ai_may_cancel_a_running_job() {
    let mut h = Harness::new(Policy::default());
    let (result, _) = h.call("submit_job", job_args("bracket"));
    h.server
        .approve(result["approval"].as_str().unwrap(), "grace")
        .unwrap();
    h.run(20.0);
    let (result, failed) = h.call("cancel_job", json!({"name": "bracket"}));
    assert!(!failed, "{result}");
    assert_eq!(result["status"], "accepted");
    h.run(5.0);
    assert_eq!(h.job_phase("bracket"), "Cancelled");
}

#[test]
fn an_ai_cannot_clear_the_build_plate() {
    let mut h = Harness::new(Policy::allow_all());
    h.call("submit_job", job_args("bracket"));
    h.run(DURATION + 10.0);
    let (tasks, _) = h.call("list_operator_tasks", json!({}));
    let task = tasks["tasks"][0].clone();
    assert_eq!(task["kind"], "RemovePart");

    let (result, failed) = h.call("complete_operator_task", json!({"name": task["name"]}));
    assert!(failed);
    assert_eq!(result["status"], "forbidden");
    let (tasks, _) = h.call("list_operator_tasks", json!({}));
    assert_eq!(tasks["tasks"][0]["name"], task["name"], "still open");
}

#[test]
fn an_ai_cannot_release_an_unknown_job_for_a_new_attempt() {
    let mut h = Harness::with_faults(
        Policy::allow_all(),
        vec![Fault::LoseContactOnStart {
            start: 1,
            for_seconds: 1000.0,
        }],
    );
    h.call("submit_job", job_args("bracket"));
    h.run(50.0);
    assert_eq!(h.job_phase("bracket"), "Unknown");
    let (result, failed) = h.call(
        "resolve_unknown_job",
        json!({"name": "bracket", "resolution": "NoPhysicalEffect"}),
    );
    assert!(failed);
    assert_eq!(result["status"], "forbidden");
    assert_eq!(h.job_phase("bracket"), "Unknown");
}

#[test]
fn every_decision_is_recorded_with_its_principal() {
    let mut h = Harness::new(Policy::default());
    let (result, _) = h.call("submit_job", job_args("bracket"));
    h.server
        .approve(result["approval"].as_str().unwrap(), "grace")
        .unwrap();
    h.call("cancel_job", json!({"name": "bracket"}));

    let log = h.server.audit_log();
    assert_eq!(log.len(), 3);
    assert_eq!(log[0].principal, "assistant");
    assert_eq!(log[0].action, "submit_job");
    assert_eq!(log[0].target, "bracket");
    assert_eq!(log[0].decision, Decision::Confirm);
    assert_eq!(log[1].principal, "grace");
    assert_eq!(log[1].action, "approve");
    assert_eq!(log[2].action, "cancel_job");
    assert_eq!(log[2].decision, Decision::Allow);
}

#[test]
fn the_host_can_add_a_note_to_the_instructions() {
    let mut h = Harness::new(Policy::default());
    h.server.set_note("Demo input: mem://part.gcode");
    let reply = h.request("initialize", json!({"protocolVersion": "2025-06-18"}));
    let instructions = reply["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("No tool starts work"));
    assert!(instructions.ends_with("Demo input: mem://part.gcode"));
}
