//! Files that make the agent start with the computer.

use std::path::Path;

use terramold_service::install::{launchd_plist, systemd_unit};

#[test]
fn the_launch_agent_starts_the_service_at_login_and_keeps_it_running() {
    let plist = launchd_plist(Path::new(
        "/Applications/Terramold.app/Contents/MacOS/terramold",
    ));
    assert!(plist.contains("<string>com.terramold.agent</string>"));
    assert!(
        plist.contains("<string>/Applications/Terramold.app/Contents/MacOS/terramold</string>")
    );
    assert!(plist.contains("<string>serve</string>"));
    assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
    assert!(plist.contains("<key>KeepAlive</key>\n  <true/>"));
}

#[test]
fn the_systemd_unit_starts_the_service_for_the_user() {
    let unit = systemd_unit(Path::new("/usr/bin/terramold"));
    assert!(unit.contains("ExecStart=/usr/bin/terramold serve"));
    assert!(unit.contains("Restart=on-failure"));
    assert!(unit.contains("WantedBy=default.target"));
}

#[test]
fn a_path_with_markup_is_escaped_in_the_plist() {
    let plist = launchd_plist(Path::new("/Users/a&b/terramold"));
    assert!(plist.contains("/Users/a&amp;b/terramold"));
}
