//! Starting the menu bar app at login.

use std::path::Path;

use terramold_tray::login::{LABEL, bundled, launch_agent};

#[test]
fn the_launch_agent_opens_the_app_at_login_once() {
    let plist = launch_agent(Path::new(
        "/Applications/Terramold.app/Contents/MacOS/terramold-tray",
    ));
    assert!(plist.contains(&format!("<string>{LABEL}</string>")));
    assert!(plist.contains("/Applications/Terramold.app/Contents/MacOS/terramold-tray"));
    assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert!(plist.contains("<key>LimitLoadToSessionType</key>\n  <string>Aqua</string>"));
    assert!(
        !plist.contains("KeepAlive"),
        "quitting the app keeps it closed"
    );
}

#[test]
fn the_agent_is_found_beside_the_app_only_inside_a_bundle() {
    let tray = Path::new("/Applications/Terramold.app/Contents/MacOS/terramold-tray");
    assert_eq!(
        bundled(tray),
        Some(Path::new("/Applications/Terramold.app/Contents/MacOS/terramold").to_path_buf())
    );
    assert_eq!(
        bundled(Path::new("/home/me/target/debug/terramold-tray")),
        None
    );
}

#[test]
fn on_windows_the_agent_is_found_beside_an_installed_app_only() {
    use terramold_tray::login::installed;
    assert_eq!(
        installed(r"C:\Users\ada\AppData\Local\Programs\Terramold\terramold-tray.exe"),
        Some(r"C:\Users\ada\AppData\Local\Programs\Terramold\terramold.exe".to_string())
    );
    assert_eq!(
        installed(r"C:\Users\ada\AppData\Local\Programs\terramold\TERRAMOLD-TRAY.EXE"),
        Some(r"C:\Users\ada\AppData\Local\Programs\terramold\terramold.exe".to_string()),
        "Windows paths ignore case"
    );
    assert_eq!(
        installed(r"C:\src\terramold\target\release\terramold-tray.exe"),
        None,
        "a build run by hand installs nothing"
    );
}
