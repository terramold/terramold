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
    /// Bambu Lab: whether prints take filament from the AMS.
    #[serde(default)]
    pub use_ams: bool,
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
    /// Bambu Lab printers in LAN mode.
    Bambu,
    /// Resin printers that speak SDCP, such as Elegoo's.
    Sdcp,
    /// Creality HALOT resin printers.
    Halot,
}

/// How the agent reaches a machine.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// A controller that serves its serial lines over TCP, such as FluidNC,
    /// grblHAL over Ethernet or an ESP3D bridge.
    Tcp {
        /// Its address on the local network.
        host: String,
        /// Its port; FluidNC uses 23.
        #[serde(default = "default_tcp_port")]
        port: u16,
    },
    /// A resin printer that speaks SDCP on the local network.
    Sdcp {
        /// Its address on the local network.
        host: String,
        /// The extension of the files it prints, such as `goo` or `ctb`.
        #[serde(default = "default_sdcp_extension")]
        extension: String,
    },
    /// A Creality HALOT resin printer on the local network.
    Halot {
        /// Its address on the local network.
        host: String,
        /// The password set on its screen.
        password: String,
        /// The extension of the files it prints, such as `cxdlpv4`.
        #[serde(default = "default_halot_extension")]
        extension: String,
    },
    /// A Bambu Lab printer in LAN mode with Developer Mode on.
    #[serde(rename_all = "camelCase")]
    BambuLan {
        /// Its address on the local network.
        host: String,
        /// Its serial number.
        serial: String,
        /// The LAN access code shown on its screen.
        access_code: String,
        /// The fingerprint of its certificate, recorded on first contact.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        certificate_sha256: Option<String>,
    },
    /// A machine behind a Terramold adapter board on the local network.
    Adapter {
        /// The adapter's address, such as `terramold-7f3c.local`.
        host: String,
        /// Its HTTP port.
        #[serde(default = "default_adapter_port")]
        port: u16,
        /// The key this computer claimed the adapter with.
        key: String,
    },
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Connection::Serial { path, baud_rate } => f
                .debug_struct("Serial")
                .field("path", path)
                .field("baud_rate", baud_rate)
                .finish(),
            Connection::Sdcp { host, extension } => f
                .debug_struct("Sdcp")
                .field("host", host)
                .field("extension", extension)
                .finish(),
            Connection::Halot {
                host, extension, ..
            } => f
                .debug_struct("Halot")
                .field("host", host)
                .field("extension", extension)
                .finish_non_exhaustive(),
            Connection::Adapter { host, port, .. } => f
                .debug_struct("Adapter")
                .field("host", host)
                .field("port", port)
                .finish_non_exhaustive(),
            Connection::Tcp { host, port } => f
                .debug_struct("Tcp")
                .field("host", host)
                .field("port", port)
                .finish(),
            Connection::BambuLan {
                host,
                serial,
                certificate_sha256,
                ..
            } => f
                .debug_struct("BambuLan")
                .field("host", host)
                .field("serial", serial)
                .field("certificate_sha256", certificate_sha256)
                .finish_non_exhaustive(),
        }
    }
}

fn default_sdcp_extension() -> String {
    "goo".into()
}

fn default_halot_extension() -> String {
    "cxdlpv4".into()
}

fn default_adapter_port() -> u16 {
    80
}

fn default_tcp_port() -> u16 {
    23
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
            Connection::Tcp { .. }
            | Connection::Sdcp { .. }
            | Connection::Halot { .. }
            | Connection::BambuLan { .. }
            | Connection::Adapter { .. } => false,
        });
        if known {
            continue;
        }
        let prefix = match dialect {
            Dialect::Grbl => "grbl",
            Dialect::Marlin => "marlin",
            Dialect::Bambu => "bambu",
            Dialect::Sdcp => "sdcp",
            Dialect::Halot => "halot",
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
    // It may hold access codes, so only its owner may read it.
    let partial = path.with_extension("partial");
    write_private(&partial, text.as_bytes()).map_err(fail)?;
    std::fs::rename(&partial, path).map_err(fail)
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}
