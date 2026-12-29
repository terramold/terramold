//! Running a tool as a separate process, with fake tools standing in for real ones.
#![cfg(unix)]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use terramold_model::digest::sha256;
use terramold_prepare::command::Isolation;
use terramold_prepare::limits::{Envelope, MachineProfile};
use terramold_prepare::{CommandPreparer, DesignInput, FailureReason, Preparer, Request, ToolSpec};

/// Writes an executable shell script that stands in for a slicer or CAM tool.
fn fake_tool(dir: &Path, body: &str) -> PathBuf {
    let path = dir.join("fake-tool");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"FakeCAM 1.4.2 (build 7)\"; exit 0; fi\n{body}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn spec(program: &Path) -> ToolSpec {
    serde_json::from_value(serde_json::json!({
        "type": "example.com/fakecam",
        "processes": ["laser"],
        "accepts": ["image/svg+xml"],
        "produces": "text/x-gcode",
        "program": program,
        "versionArgs": ["--version"],
        "args": ["{input}", "--out", "{output}", "--settings", "{settingsFile}", "--request", "{requestFile}"],
        "timeoutSeconds": 5
    }))
    .unwrap()
}

fn request(dir: &Path) -> Request {
    let path = dir.join("sign.svg");
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
    std::fs::write(&path, svg).unwrap();
    Request {
        inputs: vec![DesignInput {
            name: "design".into(),
            digest: sha256(svg.as_bytes()),
            media_type: "image/svg+xml".into(),
            path,
        }],
        machine: MachineProfile {
            envelope: Envelope::from_size(400.0, 300.0, 1.0),
            laser_max_s: Some(1000.0),
            max_power_fraction: Some(1.0),
            ..MachineProfile::default()
        },
        material_preset: Some("mdf-3mm".into()),
        settings: serde_json::json!({ "power": 0.5 }),
        work_dir: dir.join("work"),
    }
}

#[test]
fn version_is_read_from_the_tool() {
    let dir = common::temp_dir("cmd-version");
    let p = CommandPreparer::new(spec(&fake_tool(&dir, "exit 0"))).unwrap();
    assert_eq!(p.describe().version, "1.4.2");
}

#[test]
fn a_missing_program_cannot_be_used() {
    let err = CommandPreparer::new(spec(Path::new("/nonexistent/fakecam"))).unwrap_err();
    assert!(err.to_string().contains("fakecam"), "{err}");
}

#[test]
fn the_tool_output_is_returned_with_its_digest_and_analysis() {
    let dir = common::temp_dir("cmd-ok");
    let tool = fake_tool(
        &dir,
        "cat \"$5\" > /dev/null || exit 3\nprintf 'G90\\nM4 S500\\nG1 X40 Y20 F600\\nM5\\n' > \"$3\"",
    );
    let p = CommandPreparer::new(spec(&tool)).unwrap();
    let out = p.prepare(&request(&dir)).unwrap();
    let bytes = std::fs::read(&out.output).unwrap();
    assert_eq!(out.digest, sha256(&bytes));
    assert_eq!(out.media_type, "text/x-gcode");
    assert_eq!(out.bounds.unwrap().max.x, 40.0);
    assert_eq!(out.preparer.version, "1.4.2");
    assert!(out.settings_digest.starts_with("sha256:"));
}

#[test]
fn the_settings_file_holds_the_settings_in_the_tool_format() {
    let dir = common::temp_dir("cmd-settings");
    let tool = fake_tool(&dir, "cp \"$5\" \"$3\"");
    let p = CommandPreparer::new(spec(&tool)).unwrap();
    let out = p.prepare_unchecked(&request(&dir)).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&out.output).unwrap()).unwrap();
    assert_eq!(written, serde_json::json!({ "power": 0.5 }));
}

#[test]
fn the_request_file_holds_the_machine_and_the_preset() {
    let dir = common::temp_dir("cmd-request");
    let tool = fake_tool(&dir, "cp \"$7\" \"$3\"");
    let p = CommandPreparer::new(spec(&tool)).unwrap();
    let out = p.prepare_unchecked(&request(&dir)).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&out.output).unwrap()).unwrap();
    assert_eq!(written["settings"]["power"], 0.5);
    assert_eq!(written["materialPreset"], "mdf-3mm");
    assert_eq!(written["machine"]["envelope"]["max"]["x"], 400.0);
}

#[test]
fn a_failing_tool_reports_its_error_output() {
    let dir = common::temp_dir("cmd-fail");
    let tool = fake_tool(&dir, "echo 'cannot parse path' >&2\nexit 2");
    let err = CommandPreparer::new(spec(&tool))
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::ToolFailed);
    assert!(err.message.contains("cannot parse path"), "{}", err.message);
}

#[test]
fn a_tool_that_writes_nothing_fails() {
    let dir = common::temp_dir("cmd-empty");
    let tool = fake_tool(&dir, "exit 0");
    let err = CommandPreparer::new(spec(&tool))
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::ToolFailed);
}

#[test]
fn a_slow_tool_is_stopped() {
    let dir = common::temp_dir("cmd-slow");
    let tool = fake_tool(&dir, "sleep 30");
    let mut s = spec(&tool);
    s.timeout = Duration::from_millis(300);
    let started = std::time::Instant::now();
    let err = CommandPreparer::new(s)
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::ToolTimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn the_tool_does_not_inherit_the_agent_environment() {
    let dir = common::temp_dir("cmd-env");
    // Cargo sets CARGO_MANIFEST_DIR for the test process; the tool must not see it.
    let tool = fake_tool(
        &dir,
        "printf 'G1 X1 F1 ; %s %s\\n' \"${CARGO_MANIFEST_DIR:-clean}\" \"$HOME\" > \"$3\"",
    );
    assert!(std::env::var_os("CARGO_MANIFEST_DIR").is_some());
    let req = request(&dir);
    let out = CommandPreparer::new(spec(&tool))
        .unwrap()
        .prepare(&req)
        .unwrap();
    let text = std::fs::read_to_string(&out.output).unwrap();
    assert!(text.contains("clean"), "{text}");
    assert!(text.contains(req.work_dir.to_str().unwrap()), "{text}");
}

#[test]
fn a_huge_output_is_refused() {
    let dir = common::temp_dir("cmd-huge");
    let tool = fake_tool(&dir, "head -c 4096 /dev/zero > \"$3\"");
    let mut s = spec(&tool);
    s.max_output_bytes = 1024;
    let err = CommandPreparer::new(s)
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::ToolFailed);
    assert!(err.message.contains("1024"), "{}", err.message);
}

#[test]
fn prepared_gcode_over_the_limits_is_refused() {
    let dir = common::temp_dir("cmd-limits");
    let tool = fake_tool(&dir, "printf 'G90\\nG1 X500 F600\\n' > \"$3\"");
    let err = CommandPreparer::new(spec(&tool))
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::LimitExceeded);
}

#[test]
fn settings_take_the_names_the_tool_uses() {
    let dir = common::temp_dir("cmd-setting-names");
    let tool = fake_tool(&dir, "cp \"$5\" \"$3\"");
    let mut s = spec(&tool);
    s.setting_names
        .insert("nozzleDiameter".into(), "nozzle_diameter".into());
    let p = CommandPreparer::new(s).unwrap();
    let mut req = request(&dir);
    req.settings = serde_json::json!({ "nozzleDiameter": 0.6, "power": 0.5 });
    let out = p.prepare_unchecked(&req).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&out.output).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({ "nozzle_diameter": 0.6, "power": 0.5 })
    );
}

#[test]
fn ini_settings_are_written_as_key_value_lines() {
    let dir = common::temp_dir("cmd-ini");
    let tool = fake_tool(&dir, "cp \"$5\" \"$3\"");
    let mut s = spec(&tool);
    s.settings_extension = "ini".into();
    s.setting_names
        .insert("layerHeight".into(), "layer_height".into());
    let p = CommandPreparer::new(s).unwrap();
    let mut req = request(&dir);
    req.settings = serde_json::json!({ "layerHeight": 0.2, "perimeters": 3, "label": "strong" });
    let out = p.prepare_unchecked(&req).unwrap();
    let written = std::fs::read_to_string(&out.output).unwrap();
    assert_eq!(
        written,
        "label = strong\nlayer_height = 0.2\nperimeters = 3\n"
    );
}

#[test]
fn arguments_can_name_a_setting() {
    let dir = common::temp_dir("cmd-setting-arg");
    let tool = fake_tool(&dir, "echo \"$1\" > \"$3\"");
    let mut s = spec(&tool);
    s.args = vec![
        "{setting:printerProfile}".into(),
        "--out".into(),
        "{output}".into(),
    ];
    let p = CommandPreparer::new(s).unwrap();
    let mut req = request(&dir);
    req.settings = serde_json::json!({ "printerProfile": "creality-halot-r6" });
    let out = p.prepare_unchecked(&req).unwrap();
    assert_eq!(
        std::fs::read_to_string(&out.output).unwrap(),
        "creality-halot-r6\n"
    );
}

#[test]
fn the_output_extension_can_follow_a_setting() {
    let dir = common::temp_dir("cmd-setting-ext");
    let tool = fake_tool(&dir, "echo layers > \"$3\"");
    let mut s = spec(&tool);
    s.output_extension = "{setting:fileFormat}".into();
    let p = CommandPreparer::new(s).unwrap();
    let mut req = request(&dir);
    req.settings = serde_json::json!({ "fileFormat": "cxdlpv4" });
    let out = p.prepare_unchecked(&req).unwrap();
    assert_eq!(out.output.extension().unwrap(), "cxdlpv4");
}

#[test]
fn an_output_extension_that_is_not_a_plain_word_is_refused() {
    let dir = common::temp_dir("cmd-setting-ext-bad");
    let tool = fake_tool(&dir, "echo layers > \"$3\"");
    let mut s = spec(&tool);
    s.output_extension = "{setting:fileFormat}".into();
    let p = CommandPreparer::new(s).unwrap();
    let mut req = request(&dir);
    req.settings = serde_json::json!({ "fileFormat": "../../escape" });
    let err = p.prepare_unchecked(&req).unwrap_err();
    assert_eq!(err.reason, FailureReason::InvalidSettings);
}

/// The network interfaces the tool can see, one per line.
const LIST_INTERFACES: &str = "tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' ' | sort > \"$3\"";

#[test]
#[cfg(target_os = "linux")]
fn a_tool_runs_without_network_access() {
    let dir = common::temp_dir("cmd-no-network");
    let p = CommandPreparer::new(spec(&fake_tool(&dir, LIST_INTERFACES))).unwrap();
    if p.isolation() == Isolation::Unavailable {
        eprintln!("skipped: this system cannot make network namespaces");
        return;
    }
    assert_eq!(p.isolation(), Isolation::NoNetwork);
    let out = p.prepare_unchecked(&request(&dir)).unwrap();
    assert_eq!(std::fs::read_to_string(&out.output).unwrap(), "lo\n");
}

#[test]
#[cfg(target_os = "linux")]
fn a_tool_that_declares_it_needs_the_network_keeps_it() {
    let dir = common::temp_dir("cmd-network");
    let mut tool = spec(&fake_tool(&dir, LIST_INTERFACES));
    tool.network = true;
    let p = CommandPreparer::new(tool).unwrap();
    assert_eq!(p.isolation(), Isolation::Network);
    let out = p.prepare_unchecked(&request(&dir)).unwrap();
    let seen = std::fs::read_to_string(&out.output).unwrap();
    let host = std::fs::read_to_string("/proc/net/dev").unwrap();
    assert_eq!(seen.lines().count(), host.lines().count() - 2, "{seen}");
}

#[test]
fn a_tool_spec_denies_the_network_unless_it_asks() {
    let dir = common::temp_dir("cmd-network-default");
    assert!(!spec(&fake_tool(&dir, "exit 0")).network);
}

#[test]
#[cfg(target_os = "linux")]
fn a_slow_isolated_tool_is_still_stopped() {
    let dir = common::temp_dir("cmd-no-network-slow");
    let mut tool = spec(&fake_tool(&dir, "sleep 30"));
    tool.timeout = Duration::from_millis(300);
    let started = std::time::Instant::now();
    let err = CommandPreparer::new(tool)
        .unwrap()
        .prepare(&request(&dir))
        .unwrap_err();
    assert_eq!(err.reason, FailureReason::ToolTimedOut);
    assert!(started.elapsed() < Duration::from_secs(10));
}
