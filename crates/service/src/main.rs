//! The `terramold` command: runs the agent as a service on this computer.
//!
//! People are not expected to type these commands. The installer and the
//! tray app run them; they exist so that every step can also be done and
//! checked by hand.

use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use terramold_driver_serial::discover::{FirmwareKind, candidates, probe};
use terramold_service::config::{self, Dialect};
use terramold_service::console::{Console, Status};
use terramold_service::install::{LABEL, launchd_plist, systemd_unit};
use terramold_service::run::{Monitor, SerialOpener};

const USAGE: &str = "\
Usage: terramold <command>

Commands:
  serve               Watch the configured machines and serve the local console
  discover [--save]   Look for machines on serial ports; --save adds them to the site
  install-service     Start the agent at login and keep it running
  uninstall-service   Stop starting the agent at login
  config-path         Print where the site configuration lives

Options:
  --config <path>     Use another site configuration file
  --baud <rate>       Baud rate for discover (default 115200)";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("serve") => serve(&args),
        Some("discover") => discover(&args),
        Some("install-service") => install_service(),
        Some("uninstall-service") => uninstall_service(),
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
    let status = Arc::new(Mutex::new(Status::default()));
    let console = Console::start(site.console.address, Arc::clone(&status))
        .map_err(|e| format!("cannot start the console: {e}"))?;
    println!(
        "Terramold is watching {} machine(s) from {}",
        site.machines.len(),
        path.display()
    );
    println!("Console: http://{}", console.address());
    let mut monitor = Monitor::new(site.machines, SerialOpener, 5);
    loop {
        let now = monitor.tick();
        if let Ok(mut shared) = status.lock() {
            *shared = now;
        }
        thread::sleep(Duration::from_secs(2));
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
