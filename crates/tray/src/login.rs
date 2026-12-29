//! Opening the app at login and finding the agent beside it.

use std::path::{Path, PathBuf};

/// The launch agent's label for the app.
pub const LABEL: &str = "com.terramold.tray";

/// The argument a start at login passes, so the app stays in the menu bar
/// instead of opening its window.
pub const BACKGROUND: &str = "--background";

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
    <string>{BACKGROUND}</string>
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

/// The installer's folder on Windows, under the person's own programs.
pub const WINDOWS_FOLDER: &str = "Terramold";

/// The agent beside the app when the Windows installer put the app in its
/// own `Terramold` folder; `None` elsewhere, so a build run by hand starts
/// nothing. Works on the path as text, so it is tested on every platform.
pub fn installed(tray: &str) -> Option<String> {
    let (folder, file) = tray.rsplit_once(['\\', '/'])?;
    let parent = folder.rsplit(['\\', '/']).next()?;
    (file.eq_ignore_ascii_case("terramold-tray.exe") && parent.eq_ignore_ascii_case(WINDOWS_FOLDER))
        .then(|| {
            format!(
                "{folder}{}terramold.exe",
                &tray[folder.len()..=folder.len()]
            )
        })
}

/// The agent beside the app when a Linux package put both in a `bin`
/// folder (`/usr/bin`, `/opt/terramold/bin`, or an AppImage's `usr/bin`);
/// `None` for a build run by hand.
pub fn packaged(tray: &str) -> Option<String> {
    let folder = tray.strip_suffix("/terramold-tray")?;
    let packaged = folder == "/usr/bin"
        || folder == "/usr/local/bin"
        || folder.ends_with("/usr/bin")
        || (folder.starts_with("/opt/") && folder.ends_with("/bin"));
    packaged.then(|| format!("{folder}/terramold"))
}
