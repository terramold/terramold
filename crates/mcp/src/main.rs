//! `terramold-mcp`: an MCP server over standard input and output.
//!
//! Until real drivers exist it serves one simulated FDM printer, whose time
//! runs `--speed` times faster than the wall clock. Requests that the policy
//! sends for confirmation stay pending: this binary has no operator console
//! yet. `--allow-requests` lets the AI submit Jobs without confirmation.

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use terramold_agent::{AgentConfig, Site};
use terramold_driver_sim::{SimConfig, SimulatedMachine};
use terramold_mcp::Server;
use terramold_mcp::policy::{Decision, Policy, Principal, Role};
use terramold_model::fdm::FdmLimits;
use terramold_model::{ConditionStatus, Machine, digest};

const USAGE: &str = "usage: terramold-mcp [--speed <factor>] [--allow-requests]";
const DEMO_URI: &str = "mem://demo/cube.gcode";
const DEMO_GCODE: &[u8] = b"M140 S60\nM190 S60\nM104 S210\nM109 S210\nG28\nG1 Z0.2 F3000\nG1 X50 Y50 E5 F1500\nM104 S0\nM140 S0\n";
const TICK: Duration = Duration::from_millis(250);

struct Options {
    speed: f64,
    allow_requests: bool,
}

fn parse_options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        speed: 10.0,
        allow_requests: false,
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--speed" => {
                options.speed = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|v: &f64| v.is_finite() && *v > 0.0)
                    .ok_or("--speed needs a positive number")?;
            }
            "--allow-requests" => options.allow_requests = true,
            other => return Err(format!("unknown option: {other}")),
        }
    }
    Ok(options)
}

fn demo_server(options: &Options) -> Server<SimulatedMachine> {
    let mut machine = Machine::new("sim-printer-1");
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
        attempt_duration: 600.0,
        faults: Vec::new(),
    });
    let mut site = Site::new(machine, sim, AgentConfig::default());
    site.add_input(DEMO_URI, DEMO_GCODE.to_vec());

    let mut policy = Policy::default();
    if options.allow_requests {
        policy.submit_job = Decision::Allow;
    }
    let principal = Principal::automated("mcp-client", &[Role::Observer, Role::Requester]);
    let mut server = Server::new(principal, policy);
    server.add_site(site);
    server.set_note(&format!(
        "This is a simulation. Demo input: uri {DEMO_URI}, digest {}, mediaType text/x-gcode, process fdm.",
        digest::sha256(DEMO_GCODE)
    ));
    server
}

fn main() -> ExitCode {
    let options = match parse_options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut server = demo_server(&options);

    let (lines, incoming) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if lines.send(line).is_err() {
                break;
            }
        }
    });

    let mut stdout = io::stdout().lock();
    let mut clock = 0.0;
    let mut last = Instant::now();
    loop {
        let message = match incoming.recv_timeout(TICK) {
            Ok(line) => Some(line),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return ExitCode::SUCCESS,
        };
        let step = last.elapsed().as_secs_f64() * options.speed;
        last = Instant::now();
        for site in server.sites_mut() {
            site.driver_mut().advance(step);
        }
        clock += step;
        server.tick(clock);

        let Some(message) = message.filter(|m| !m.trim().is_empty()) else {
            continue;
        };
        if let Some(response) = server.handle(&message) {
            let written = writeln!(stdout, "{response}").and_then(|()| stdout.flush());
            if written.is_err() {
                return ExitCode::FAILURE;
            }
        }
    }
}
