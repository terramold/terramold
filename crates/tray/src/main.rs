//! The menu bar app's entry point.

// No console window behind the app on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod app;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn main() {
    app::run();
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn main() {
    eprintln!(
        "The Terramold app runs on macOS, Windows and Linux. \
         On this system, open the agent's panel at {}.",
        terramold_tray::status::DEFAULT_CONSOLE
    );
    std::process::exit(1);
}
