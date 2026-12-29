//! Opening the app at login and finding the agent beside it.

use std::path::{Path, PathBuf};

/// The launch agent's label for the app.
pub const LABEL: &str = "com.terramold.tray";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A launch agent that opens the app once at login, in the person's
/// graphical session. Quitting the app keeps it closed until next login.
pub fn launch_agent(program: &Path) -> String {
    let program = escape(&program.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{program}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>LimitLoadToSessionType</key>
  <string>Aqua</string>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    )
}

/// The agent shipped beside the app, when the app runs from an app
/// bundle; `None` elsewhere, so a build run by hand installs nothing.
pub fn bundled(tray: &Path) -> Option<PathBuf> {
    let folder = tray.parent()?;
    let inside_bundle = folder.ends_with("Contents/MacOS")
        && folder
            .parent()?
            .parent()?
            .extension()
            .is_some_and(|e| e == "app");
    inside_bundle.then(|| folder.join("terramold"))
}
