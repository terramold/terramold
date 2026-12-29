//! The Terramold app: a window, a menu bar or tray icon, and the keeper of
//! the agent on systems without a service manager.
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
pub mod window;
