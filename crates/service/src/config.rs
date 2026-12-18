//! The site configuration: which machines the agent serves and how to
//! reach them.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The configuration of one site.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SiteConfig {
    /// The machines the agent serves.
    #[serde(default)]
    pub machines: Vec<MachineConfig>,
    /// The local console.
    #[serde(default)]
    pub console: ConsoleConfig,
    /// What each machine is, by machine name, for planning work on it.
    #[serde(default)]
    pub setup: BTreeMap<String, MachineSetup>,
}

/// What a machine is and what it may do, beyond how to reach it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineSetup {
    /// The process it offers, such as `fdm`, `cnc` or `laser`. Without it,
    /// the firmware's usual process.
    pub process: Option<String>,
    /// Labels Batches and prepared files may select it by.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Its own values for machine-bound settings, such as `nozzleDiameter`.
    #[serde(default)]
    pub settings: Map<String, Value>,
    /// Whether it may run with nobody there. Off unless set.
    #[serde(default)]
    pub unattended: bool,
    /// The work area in millimetres: X, Y and Z.
    pub size_mm: Option<[f64; 3]>,
    /// Highest feed rate, in millimetres per minute.
    pub max_feed_rate: Option<f64>,
    /// Highest nozzle temperature, for printers.
    pub max_nozzle_temperature: Option<f64>,
    /// Highest bed temperature, for printers.
    pub max_bed_temperature: Option<f64>,
}

/// The local console.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConsoleConfig {
    /// Where it listens. Only loopback addresses are accepted.
    pub address: SocketAddr,
}

impl Default for ConsoleConfig {
    fn default() -> Self {
        Self {
            address: SocketAddr::from(([127, 0, 0, 1], 7878)),
        }
    }
}

/// A machine and how to reach it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineConfig {
    /// Unique name within the site.
    pub name: String,
    /// The firmware it runs.
    pub dialect: Dialect,
    /// How the agent reaches it.
    pub connection: Connection,
    /// GRBL: the highest spindle speed or laser power an input may set.
    pub max_spindle_speed: Option<f64>,
}

/// A firmware family the service can drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    /// GRBL controllers, for CNC machines and lasers.
    Grbl,
    /// Marlin printers.
    Marlin,
}

/// How the agent reaches a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Connection {
    /// A serial line, usually over USB.
    #[serde(rename_all = "camelCase")]
    Serial {
        /// The device, such as `/dev/cu.wchusbserial1420` or `COM3`.
        path: String,
        /// Its baud rate.
        #[serde(default = "default_baud_rate")]
        baud_rate: u32,
    },
}

fn default_baud_rate() -> u32 {
    115_200
}

/// Where the configuration lives for a person whose home is `home`.
pub fn default_path(home: impl AsRef<Path>) -> PathBuf {
    let home = home.as_ref();
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Terramold/site.json")
    } else {
        home.join(".config/terramold/site.json")
    }
}

/// Reads the configuration at `path`; a missing file is an empty site.
pub fn load(path: &Path) -> Result<SiteConfig, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SiteConfig::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Adds every found machine whose path the site does not know yet, named
/// after its firmware, and returns how many were added.
pub fn add_found(config: &mut SiteConfig, found: &[(String, Dialect)], baud_rate: u32) -> usize {
    let mut added = 0;
    for (path, dialect) in found {
        let known = config.machines.iter().any(|m| match &m.connection {
            Connection::Serial { path: p, .. } => p == path,
        });
        if known {
            continue;
        }
        let prefix = match dialect {
            Dialect::Grbl => "grbl",
            Dialect::Marlin => "marlin",
        };
        let name = (1..)
            .map(|n| format!("{prefix}-{n}"))
            .find(|n| !config.machines.iter().any(|m| &m.name == n))
            .unwrap_or_default();
        config.machines.push(MachineConfig {
            name,
            dialect: *dialect,
            connection: Connection::Serial {
                path: path.clone(),
                baud_rate,
            },
            max_spindle_speed: None,
        });
        added += 1;
    }
    added
}

/// Writes the configuration to `path`, creating its folder.
pub fn save(path: &Path, config: &SiteConfig) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let mut text = serde_json::to_string_pretty(config).map_err(|e| e.to_string())?;
    text.push('\n');
    std::fs::write(path, text).map_err(fail)
}
