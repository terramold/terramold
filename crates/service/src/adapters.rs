//! Terramold adapter boards on the local network: finding them, telling
//! what they drive, and adding one to the site once a person has pressed
//! its button.

use std::net::IpAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use terramold_driver_adapter::ConnectError;
use terramold_driver_http::{HttpTransport, Transport};

use crate::config::{self, Connection, Dialect, MachineConfig, SiteConfig};

/// An adapter board that answered on the network.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Found {
    /// The serial number printed on the board, such as `tma-01-7f3c`.
    pub serial: String,
    /// Where it answers.
    pub host: String,
    /// Its HTTP port.
    pub port: u16,
    /// Whether some computer has claimed it already.
    pub claimed: bool,
    /// The firmware family of the machine it sits on, once recognised.
    pub dialect: Option<Dialect>,
    /// That firmware's name and version, such as `Grbl 1.1h`.
    pub firmware: Option<String>,
}

/// Why a board could not be added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// Nobody pressed the board's button in the last minute.
    PressTheButton,
    /// Anything else, for people.
    Other(String),
}

/// Why a board without a recognised machine cannot be added yet.
const NOT_RECOGNISED: &str = "the board has not recognised its machine yet: check that the machine is on and its USB cable is plugged in";

/// What the board at `host`:`port` is, from its `GET /v1/adapter` answer.
pub fn describe(host: &str, port: u16, about: &[u8]) -> Option<Found> {
    let about: Value = serde_json::from_slice(about).ok()?;
    let adapter = about.get("adapter")?;
    let firmware = adapter.get("firmware").filter(|f| !f.is_null());
    let dialect = firmware
        .and_then(|f| f.get("family"))
        .and_then(Value::as_str)
        .and_then(|family| match family {
            "Grbl" => Some(Dialect::Grbl),
            "Marlin" => Some(Dialect::Marlin),
            _ => None,
        });
    Some(Found {
        serial: adapter.get("serial")?.as_str()?.to_string(),
        host: host.to_string(),
        port,
        claimed: adapter
            .get("claimed")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        dialect,
        firmware: firmware
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// Adds `found` to `config` as a machine reached through the board with
/// `key`, or gives the machine already there the new key. Returns its name.
pub fn add(config: &mut SiteConfig, found: &Found, key: &str) -> Result<String, String> {
    let dialect = found.dialect.ok_or_else(|| NOT_RECOGNISED.to_string())?;
    let connection = Connection::Adapter {
        host: found.host.clone(),
        port: found.port,
        key: key.to_string(),
    };
    if let Some(machine) = config.machines.iter_mut().find(|m| m.name == found.serial) {
        machine.dialect = dialect;
        machine.connection = connection;
        return Ok(machine.name.clone());
    }
    config.machines.push(MachineConfig {
        name: found.serial.clone(),
        dialect,
        connection,
        max_spindle_speed: None,
    });
    Ok(found.serial.clone())
}

/// A new key to claim a board with: 43 random letters and digits.
pub fn new_key() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 43];
    getrandom::getrandom(&mut bytes).expect("the system has no random numbers");
    bytes
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect()
}

fn transport(host: &str, port: u16) -> HttpTransport {
    HttpTransport::new(
        &format!("http://{host}:{port}"),
        None,
        Duration::from_secs(4),
    )
}

/// The boards that announce themselves on the local network within
/// `wait`, each asked what it is.
pub fn find(wait: Duration) -> Vec<Found> {
    browse(wait)
        .into_iter()
        .filter_map(|(host, port)| {
            let about = transport(&host, port).get("/v1/adapter").ok()?;
            describe(&host, port, &about)
        })
        .collect()
}

/// Where boards answer, from their DNS-SD announcements.
fn browse(wait: Duration) -> Vec<(String, u16)> {
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(events) = daemon.browse(&format!("{}.local.", terramold_adapter::SERVICE_TYPE)) else {
        let _ = daemon.shutdown();
        return Vec::new();
    };
    let deadline = Instant::now() + wait;
    let mut found = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match events.recv_timeout(left) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(service)) => {
                // An IPv4 address works everywhere; a .local name needs
                // the system's own mDNS resolver.
                let host = service
                    .addresses
                    .iter()
                    .map(|a| a.to_ip_addr())
                    .find(IpAddr::is_ipv4)
                    .map_or_else(
                        || service.host.trim_end_matches('.').to_string(),
                        |ip| ip.to_string(),
                    );
                let entry = (host, service.port);
                if !found.contains(&entry) {
                    found.push(entry);
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = daemon.shutdown();
    found
}

/// Claims the board at `host`:`port` with a new key and adds its machine
/// to the site file at `path`. A person must have pressed its button in
/// the last minute.
pub fn claim(path: &Path, host: &str, port: u16) -> Result<String, ClaimError> {
    let mut link = transport(host, port);
    let about = link
        .get("/v1/adapter")
        .map_err(|e| ClaimError::Other(format!("{host}: {e}")))?;
    let found = describe(host, port, &about)
        .ok_or_else(|| ClaimError::Other(format!("{host} is not a Terramold adapter")))?;
    if found.dialect.is_none() {
        return Err(ClaimError::Other(NOT_RECOGNISED.into()));
    }
    let key = new_key();
    terramold_driver_adapter::claim(&mut link, &key).map_err(|e| match e {
        ConnectError::PressTheButton => ClaimError::PressTheButton,
        ConnectError::Unreachable(m) | ConnectError::Unexpected(m) => ClaimError::Other(m),
    })?;
    let mut site = config::load(path).map_err(ClaimError::Other)?;
    let name = add(&mut site, &found, &key).map_err(ClaimError::Other)?;
    config::save(path, &site).map_err(ClaimError::Other)?;
    Ok(name)
}
