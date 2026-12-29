//! The Terramold adapter: a small computer, such as the official ESP32-S3
//! adapter board, that sits next to one machine and serves that machine's
//! driver to an agent over the local network.
//!
//! The agent keeps every decision: leases, preconditions, safety limits and
//! the Job lifecycle. The adapter only runs the driver next to the machine,
//! so that a whole attempt is sent to it before the attempt starts and a
//! dropped Wi-Fi link never stops the machine halfway.
//!
//! This crate holds everything that does not depend on the hardware: the
//! HTTP API ([`Adapter::handle`]), how the adapter is claimed by one agent
//! ([`claim`]), how the firmware on the machine is recognised ([`detect`]),
//! the Wi-Fi setup form ([`setup`]) and the wire format both sides share
//! ([`wire`]). The firmware adds the radio, the ports and the storage.

pub mod claim;
pub mod detect;
pub mod setup;
pub mod wire;

mod service;

pub use service::{Adapter, AdapterInfo, MAX_INPUT_BYTES, Request, Response};

/// The DNS-SD service type adapters announce on the local network.
pub const SERVICE_TYPE: &str = "_terramold-adapter._tcp";

/// The version of the adapter API, the first segment of every path.
pub const API_VERSION: &str = "v1";
