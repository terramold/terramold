//! The Terramold agent as a service on a workshop computer (ADR 0009).
//!
//! The service reads the site configuration, connects to each machine,
//! reconciles its Jobs and shows a local console on this computer only.
//! [`install`] writes the files that make it start with the computer, so
//! nobody needs a terminal after installing it.

pub mod adapters;
pub mod cloud;
pub mod config;
pub mod console;
pub mod install;
pub mod pair;
pub mod remote;
pub mod run;
pub mod stations;
pub mod work;
pub mod workshop;
