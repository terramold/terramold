//! Files that make the agent start with the computer: a launch agent on
//! macOS and a systemd user unit on Linux.

use std::path::Path;

/// The launch agent's label.
pub const LABEL: &str = "com.terramold.agent";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// A launch agent that runs `program serve` at login and restarts it.
pub fn launchd_plist(program: &Path) -> String {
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
    <string>serve</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>ProcessType</key>
  <string>Background</string>
</dict>
</plist>
"#
    )
}

/// A systemd user unit that runs `program serve` and restarts it.
pub fn systemd_unit(program: &Path) -> String {
    format!(
        "[Unit]\nDescription=Terramold agent\nAfter=network-online.target\n\n\
         [Service]\nExecStart={} serve\nRestart=on-failure\nRestartSec=5\n\n\
         [Install]\nWantedBy=default.target\n",
        program.display()
    )
}
