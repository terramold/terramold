//! The `terramold` command: runs the agent as a service on this computer.
//!
//! People are not expected to type these commands. The installer and the
//! tray app run them; they exist so that every step can also be done and
//! checked by hand.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use terramold_driver_serial::discover::{FirmwareKind, candidates, probe};
use terramold_prepare::{CommandPreparer, GcodePreparer, Registry, catalog};
use terramold_service::adapters;
use terramold_service::cloud::{Cloud, HttpJson};
use terramold_service::config::{self, Connection, Dialect, SiteConfig};
use terramold_service::console::{
    Account, Actions, Console, JobSummary, MachineSummary, Status, TaskSummary, batch_summary,
};
use terramold_service::install::{LABEL, launchd_plist, systemd_unit};
use terramold_service::pair::{self, DEFAULT_API, HttpForm};
use terramold_service::remote::{Outcome, carry_out};
use terramold_service::run::{Monitor, SerialOpener, open_machine};
use terramold_service::stations;
use terramold_service::work::HttpFiles;
use terramold_service::workshop::{Context, Workshop, load_ledger, save_ledger};

const USAGE: &str = "\
Usage: terramold <command>

Commands:
  serve               Watch the configured machines and serve the local console
  discover [--save]   Look for machines on serial ports; --save adds them to the site
  install-service     Start the agent at login and keep it running
  uninstall-service   Stop starting the agent at login
  pair [--name <n>]   Pair this computer with your Terramold account by a code
  unpair              Forget the pairing on this computer
  config-path         Print where the site configuration lives

Options:
  --config <path>     Use another site configuration file
  --baud <rate>       Baud rate for discover (default 115200)
  --api <url>         Terramold API (default https://api.terramold.com,
                      or TERRAMOLD_API_URL)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => serve(&args),
        Some("discover") => discover(&args),
        Some("install-service") => install_service(),
        Some("uninstall-service") => uninstall_service(),
        Some("pair") => pair(&args),
        Some("unpair") => unpair(&args),
        Some("config-path") => config_path(&args).map(|p| println!("{}", p.display())),
        Some("--version" | "-V") => {
            println!("terramold {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("help" | "--help" | "-h") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(format!("unknown command `{other}`\n\n{USAGE}")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("terramold: {message}");
            ExitCode::FAILURE
        }
    }
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| "cannot tell where your home folder is".into())
}

fn config_path(args: &[String]) -> Result<PathBuf, String> {
    match option(args, "--config") {
        Some(path) => Ok(PathBuf::from(path)),
        None => Ok(config::default_path(home()?)),
    }
}

fn serve(args: &[String]) -> Result<(), String> {
    let path = config_path(args)?;
    let site = config::load(&path)?;
    let status = Arc::new(Mutex::new(Status {
        computer: computer_name(),
        ..Status::default()
    }));
    let credential_file = path.with_file_name("credential.json");
    let api = api(args);
    let pairing = Arc::new(Mutex::new(false));
    let pair_action = {
        let (status, credential_file, api) =
            (Arc::clone(&status), credential_file.clone(), api.clone());
        let pairing = Arc::clone(&pairing);
        Arc::new(move || start_pairing(&status, &credential_file, &api, &pairing))
            as terramold_service::console::Action
    };
    // The serve loop reads the site file on every pass, so a change made
    // here takes effect within seconds.
    let remote_action = {
        let (site_file, status) = (path.to_path_buf(), Arc::clone(&status));
        Arc::new(move |allowed: bool| {
            config::set_remote_control(&site_file, allowed)?;
            if let Ok(mut shown) = status.lock() {
                shown.remote_control = allowed;
            }
            Ok(())
        }) as terramold_service::console::RemoteControl
    };
    // A board added from the window joins once the machines open again.
    let reload = Arc::new(AtomicBool::new(false));
    let claim_action = {
        let (site_file, reload) = (path.to_path_buf(), Arc::clone(&reload));
        Arc::new(move |host: &str, port: u16| {
            let name = adapters::claim(&site_file, host, port)?;
            reload.store(true, Ordering::SeqCst);
            Ok(name)
        }) as terramold_service::console::ClaimAdapter
    };
    let console = Console::start_full(
        site.console.address,
        Arc::clone(&status),
        Actions {
            pair: Some(pair_action),
            remote_control: Some(remote_action),
            find_adapters: Some(Arc::new(|| adapters::find(Duration::from_secs(4)))),
            claim_adapter: Some(claim_action),
        },
    )
    .map_err(|e| format!("cannot start the console: {e}"))?;
    println!(
        "Terramold is watching {} machine(s) from {}",
        site.machines.len(),
        path.display()
    );
    println!("Console: http://{}", console.address());
    if pair::load(&credential_file)?.is_none() {
        println!("Not paired: watching only. Connect it to your account from the console.");
        let mut monitor = Monitor::new(site.machines.clone(), SerialOpener, 5);
        while pair::load(&credential_file)?.is_none() {
            if reload.swap(false, Ordering::SeqCst) {
                monitor = Monitor::new(config::load(&path)?.machines, SerialOpener, 5);
            }
            let now = monitor.tick();
            if let Ok(mut shared) = status.lock() {
                shared.machines = now.machines;
            }
            thread::sleep(Duration::from_secs(2));
        }
    }
    let credential =
        pair::load(&credential_file)?.ok_or_else(|| "the pairing disappeared".to_string())?;
    if let Ok(mut shared) = status.lock() {
        shared.account = Account::Paired;
    }
    loop {
        // Returns only when the machines must open again.
        let site = config::load(&path)?;
        serve_paired(
            &path,
            &site,
            credential.clone(),
            &credential_file,
            &api,
            &status,
            &reload,
        )?;
        println!("Opening the machines again");
    }
}

/// Starts pairing this computer in the background, unless it already is
/// pairing, and shows the code on the console.
fn start_pairing(
    status: &Arc<Mutex<Status>>,
    credential_file: &Path,
    api: &str,
    busy: &Arc<Mutex<bool>>,
) {
    {
        let Ok(mut busy) = busy.lock() else { return };
        if *busy || matches!(pair::load(credential_file), Ok(Some(_))) {
            return;
        }
        *busy = true;
    }
    let (status, credential_file, api) = (
        Arc::clone(status),
        credential_file.to_path_buf(),
        api.to_string(),
    );
    let set = move |account: Account| {
        if let Ok(mut shared) = status.lock() {
            shared.account = account;
        }
    };
    let busy = Arc::clone(busy);
    thread::spawn(move || {
        let http = HttpForm::default();
        let outcome = pair::start(&http, &api, &computer_name()).and_then(|pairing| {
            set(Account::Pairing {
                code: pairing.user_code.clone(),
                url: pairing.verification_uri_complete.clone(),
            });
            let credential = pair::pair(&http, &api, &pairing, &mut thread::sleep)?;
            pair::save(&credential_file, &credential)
        });
        match outcome {
            Ok(()) => set(Account::Paired),
            Err(message) => set(Account::Failed { message }),
        }
        if let Ok(mut busy) = busy.lock() {
            *busy = false;
        }
    });
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The preparers this computer has: the built-in G-code one and every
/// catalogued tool that is installed.
fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.add(Box::new(GcodePreparer));
    for spec in catalog::built_in() {
        if let Ok(preparer) = CommandPreparer::new(spec) {
            registry.add(Box::new(preparer));
        }
    }
    registry
}

/// Takes work from terramold.com and runs it on this computer's machines.
fn serve_paired(
    config_file: &Path,
    site: &SiteConfig,
    credential: pair::Credential,
    credential_file: &Path,
    api: &str,
    status: &Mutex<Status>,
    reload: &AtomicBool,
) -> Result<(), String> {
    let mut stations = Vec::new();
    let mut missing = Vec::new();
    let mut pinned = site.clone();
    for (index, machine) in site.machines.iter().enumerate() {
        match open_machine(machine, site.setup.get(&machine.name)) {
            Ok((driver, pin)) => {
                if let (
                    Some(pin),
                    Connection::BambuLan {
                        certificate_sha256, ..
                    },
                ) = (pin, &mut pinned.machines[index].connection)
                {
                    *certificate_sha256 = Some(pin);
                    config::save(config_file, &pinned)?;
                    println!("Pinned the certificate of {}", machine.name);
                }
                stations.push(stations::station(machine, site, driver));
            }
            Err(reason) => missing.push(MachineSummary {
                name: machine.name.clone(),
                firmware: format!("{:?}", machine.dialect).to_lowercase(),
                connected: false,
                phase: "Offline".into(),
                message: Some(format!("Cannot open the machine: {reason}")),
            }),
        }
    }
    let state_file = config_file.with_file_name("state.json");
    let work_dir = config_file.with_file_name("work");
    let mut workshop = Workshop::restore(stations, load_ledger(&state_file)?);
    let (http, form, files, registry) = (
        HttpJson::default(),
        HttpForm::default(),
        HttpFiles::default(),
        registry(),
    );
    let mut cloud = Cloud::new(&http, &form, api, credential, credential_file.to_path_buf());
    let context = Context {
        files: &files,
        registry: &registry,
        work_dir: &work_dir,
    };
    println!("Paired: taking work from {api}");
    let mut remote_control = site.remote_control_allowed();
    let started = Instant::now();
    let mut watched = false;
    loop {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let result = workshop.cycle(&mut cloud, &context, started.elapsed().as_secs_f64(), wall);
        if let Err(e) = &result {
            eprintln!("{e}");
        }
        if let Err(e) = save_ledger(&state_file, workshop.ledger()) {
            eprintln!("{e}");
        }
        let report = workshop.report();
        let mut machines: Vec<MachineSummary> = report
            .machines
            .iter()
            .map(|m| MachineSummary {
                name: m.name.clone(),
                firmware: m.driver.clone(),
                connected: m.state != "offline",
                phase: capitalized(&m.state),
                message: result.as_ref().err().cloned(),
            })
            .collect();
        machines.extend(missing.iter().cloned());
        let name_of = |key: &str| {
            report
                .machines
                .iter()
                .find(|m| m.key == key)
                .map_or_else(|| key.to_string(), |m| m.name.clone())
        };
        let jobs = report
            .machines
            .iter()
            .filter_map(|m| {
                m.job.as_ref().map(|job| JobSummary {
                    machine: m.name.clone(),
                    title: job.title.clone(),
                    progress: job.progress,
                })
            })
            .collect();
        let tasks = report
            .tasks
            .iter()
            .map(|t| TaskSummary {
                key: t.key.clone(),
                machine: name_of(&t.machine_key),
                text: t.text.clone(),
            })
            .collect();
        let batches = workshop
            .ledger()
            .batches
            .values()
            .map(batch_summary)
            .collect();
        if let Ok(mut shared) = status.lock() {
            shared.machines = machines;
            shared.jobs = jobs;
            shared.tasks = tasks;
            shared.batches = batches;
        }
        if reload.swap(false, Ordering::SeqCst) {
            return Ok(());
        }
        // The switch may change while the agent runs: read it again.
        if let Ok(fresh) = config::load(config_file) {
            remote_control = fresh.remote_control_allowed();
        }
        if let Ok(mut shared) = status.lock() {
            shared.remote_control = remote_control;
        }
        // Hold a long poll so a command sent from far away lands at once
        // (communities ADR 032): every second while someone watches, else
        // at the usual pace. Without the relay, just wait.
        match cloud.commands(if watched { 1 } else { 5 }) {
            Ok(Some(poll)) => {
                watched = poll.watched;
                for command in &poll.commands {
                    let outcome = carry_out(&mut workshop, command, remote_control);
                    println!(
                        "From terramold.com: {:?} {}: {}",
                        command.kind,
                        command.machine,
                        outcome.state()
                    );
                    if let Err(e) = cloud.answer(&command.id, &outcome) {
                        eprintln!("{e}");
                    }
                }
                for id in &poll.unknown {
                    let outcome = Outcome::Refused(
                        "This Terramold app does not know this command. Update it.".to_owned(),
                    );
                    if let Err(e) = cloud.answer(id, &outcome) {
                        eprintln!("{e}");
                    }
                }
            }
            Ok(None) => thread::sleep(Duration::from_secs(5)),
            Err(e) => {
                eprintln!("{e}");
                thread::sleep(Duration::from_secs(5));
            }
        }
    }
}

fn discover(args: &[String]) -> Result<(), String> {
    let baud: u32 = option(args, "--baud")
        .unwrap_or("115200")
        .parse()
        .map_err(|_| "--baud takes a number".to_string())?;
    let mut found = Vec::new();
    let ports = candidates();
    if ports.is_empty() {
        println!("No serial ports that look like a machine. Check the USB cable carries data.");
    }
    for path in ports {
        let answer = terramold_driver_serial::open(&path, baud)
            .map_err(|e| e.to_string())
            .and_then(|mut port| {
                probe(&mut port, Duration::from_secs(3)).map_err(|e| e.to_string())
            });
        match answer {
            Ok(Some(machine)) => {
                println!(
                    "{path}: {:?} {} {}",
                    machine.firmware,
                    machine.version,
                    machine.state.unwrap_or_default()
                );
                let dialect = match machine.firmware {
                    FirmwareKind::Grbl => Dialect::Grbl,
                    FirmwareKind::Marlin => Dialect::Marlin,
                };
                found.push((path, dialect));
            }
            Ok(None) => println!("{path}: no known firmware answered"),
            Err(error) => println!("{path}: {error}"),
        }
    }
    if args.iter().any(|a| a == "--save") && !found.is_empty() {
        let path = config_path(args)?;
        let mut site = config::load(&path)?;
        let added = config::add_found(&mut site, &found, baud);
        config::save(&path, &site)?;
        println!("Added {added} machine(s) to {}", path.display());
    }
    Ok(())
}

fn service_file() -> Result<PathBuf, String> {
    let home = home()?;
    if cfg!(target_os = "macos") {
        Ok(home.join(format!("Library/LaunchAgents/{LABEL}.plist")))
    } else if cfg!(target_os = "linux") {
        Ok(home.join(".config/systemd/user/terramold.service"))
    } else {
        Err("installing the service on this system is done by the installer".into())
    }
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} {} failed: {status}", args.join(" ")))
    }
}

fn install_service() -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = service_file()?;
    let content = if cfg!(target_os = "macos") {
        launchd_plist(&program)
    } else {
        systemd_unit(&program)
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&file, content).map_err(|e| format!("{}: {e}", file.display()))?;
    if cfg!(target_os = "macos") {
        let _ = run("launchctl", &["unload", &file.to_string_lossy()]);
        run("launchctl", &["load", "-w", &file.to_string_lossy()])?;
    } else {
        run("systemctl", &["--user", "daemon-reload"])?;
        run(
            "systemctl",
            &["--user", "enable", "--now", "terramold.service"],
        )?;
    }
    println!("Terramold now starts at login: {}", file.display());
    Ok(())
}

fn uninstall_service() -> Result<(), String> {
    let file = service_file()?;
    if cfg!(target_os = "macos") {
        let _ = run("launchctl", &["unload", "-w", &file.to_string_lossy()]);
    } else {
        let _ = run(
            "systemctl",
            &["--user", "disable", "--now", "terramold.service"],
        );
    }
    match std::fs::remove_file(&file) {
        Ok(()) => println!("Terramold no longer starts at login."),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("It was not installed."),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    Ok(())
}

fn credential_path(args: &[String]) -> Result<PathBuf, String> {
    let config = config_path(args)?;
    Ok(config.with_file_name("credential.json"))
}

fn api(args: &[String]) -> String {
    option(args, "--api")
        .map(str::to_string)
        .or_else(|| std::env::var("TERRAMOLD_API_URL").ok())
        .unwrap_or_else(|| DEFAULT_API.to_string())
}

/// The name people know this computer by.
fn computer_name() -> String {
    let asked = if cfg!(target_os = "macos") {
        Command::new("scutil")
            .args(["--get", "ComputerName"])
            .output()
    } else {
        Command::new("hostname").output()
    };
    asked
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "Terramold agent".into())
}

fn pair(args: &[String]) -> Result<(), String> {
    let path = credential_path(args)?;
    if pair::load(&path)?.is_some() {
        println!("This computer is already paired. Run `terramold unpair` first to pair it again.");
        return Ok(());
    }
    let api = api(args);
    let name = option(args, "--name").map_or_else(computer_name, str::to_string);
    let http = HttpForm::default();
    let pairing = pair::start(&http, &api, &name)?;
    println!("To pair {name}, open {}", pairing.verification_uri);
    println!("and type the code  {}", pairing.user_code);
    println!("(or open {})", pairing.verification_uri_complete);
    println!("Waiting for you to confirm…");
    let credential = pair::pair(&http, &api, &pairing, &mut thread::sleep)?;
    pair::save(&path, &credential)?;
    println!("Paired. This computer is now part of your Terramold account.");
    Ok(())
}

fn unpair(args: &[String]) -> Result<(), String> {
    let path = credential_path(args)?;
    match std::fs::remove_file(&path) {
        Ok(()) => println!(
            "This computer forgot its pairing. Remove it from your account on terramold.com too."
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!("This computer is not paired.")
        }
        Err(e) => return Err(format!("{}: {e}", path.display())),
    }
    Ok(())
}
