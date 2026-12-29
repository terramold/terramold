//! The menu bar app's entry point.

// No console window behind the app on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod app;

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() {
    app::run();
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!(
        "The Terramold menu bar app runs on macOS and Windows. \
         On this system, open the agent's panel at {}.",
        terramold_tray::status::DEFAULT_CONSOLE
    );
    std::process::exit(1);
}
