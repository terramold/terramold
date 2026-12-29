//! The Terramold menu bar app.
//!
//! The app is a thin window on the agent: it reads the agent's local
//! console, shows the machines and where the computer stands with an
//! account, and asks the console to pair. Everything here but the event
//! loop in `main.rs` is plain logic, so it is tested on every platform.

pub mod icon;
pub mod login;
pub mod menu;
pub mod status;
pub mod supervisor;
