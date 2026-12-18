//! Getting a tool that is not installed: the official release, downloaded
//! on demand when the site allows it and checked against a trusted digest.
#![cfg(unix)]
mod common;

use std::cell::Cell;
use std::path::PathBuf;

use terramold_model::digest::sha256;
use terramold_prepare::install::{Fetch, InstallError, Installer, Release, resolve};
use terramold_prepare::{Preparer, ToolSpec};

const TOOL: &str = "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo \"FakeSlicer 2.3.1\"; exit 0; fi\nexit 0\n";

/// Serves fixed bytes for any URL and counts the downloads.
struct FakeFetch {
    bytes: Vec<u8>,
    calls: Cell<u32>,
}

impl FakeFetch {
    fn new(bytes: &[u8]) -> Self {
        Self {
            bytes: bytes.to_vec(),
            calls: Cell::new(0),
        }
    }
}

impl Fetch for FakeFetch {
    fn fetch(&self, _url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        self.calls.set(self.calls.get() + 1);
        if self.bytes.len() as u64 > max_bytes {
            return Err("too large".into());
        }
        Ok(self.bytes.clone())
    }
}

fn release(digest: &str) -> Release {
    serde_json::from_value(serde_json::json!({
        "type": "example.com/fakeslicer",
        "version": "2.3.1",
        "url": "https://releases.example.com/fakeslicer-2.3.1",
        "digest": digest,
        "fileName": "fake-slicer",
    }))
    .unwrap()
}

fn spec() -> ToolSpec {
    serde_json::from_value(serde_json::json!({
        "type": "example.com/fakeslicer",
        "processes": ["fdm"],
        "accepts": ["model/stl"],
        "produces": "text/x-gcode",
        "program": "fake-slicer-that-is-not-installed",
        "args": ["{input}", "{output}"],
    }))
    .unwrap()
}

fn tools_dir(name: &str) -> PathBuf {
    common::temp_dir(name).join("tools")
}

#[test]
fn a_download_is_refused_unless_the_site_allows_it() {
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(tools_dir("install-refused"), false, &fetch);
    let err = installer
        .install(&release(&sha256(TOOL.as_bytes())))
        .unwrap_err();
    assert!(matches!(err, InstallError::NotAllowed(_)), "{err}");
    assert_eq!(fetch.calls.get(), 0);
}

#[test]
fn a_download_with_the_wrong_digest_is_not_kept() {
    let dir = tools_dir("install-digest");
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(dir.clone(), true, &fetch);
    let err = installer
        .install(&release(&sha256(b"something else")))
        .unwrap_err();
    assert!(matches!(err, InstallError::DigestMismatch { .. }), "{err}");
    assert!(
        !dir.join("example.com/fakeslicer/2.3.1/fake-slicer")
            .exists()
    );
}

#[test]
fn only_https_downloads_are_accepted() {
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(tools_dir("install-http"), true, &fetch);
    let mut r = release(&sha256(TOOL.as_bytes()));
    r.url = "http://releases.example.com/fakeslicer".into();
    let err = installer.install(&r).unwrap_err();
    assert!(matches!(err, InstallError::InsecureUrl(_)), "{err}");
    assert_eq!(fetch.calls.get(), 0);
}

#[test]
fn a_verified_download_is_installed_once_and_reused() {
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(tools_dir("install-ok"), true, &fetch);
    let r = release(&sha256(TOOL.as_bytes()));
    let first = installer.install(&r).unwrap();
    let second = installer.install(&r).unwrap();
    assert_eq!(first, second);
    assert!(first.ends_with("fake-slicer"));
    assert_eq!(fetch.calls.get(), 1);
}

#[test]
fn an_installed_tool_wins_over_a_download() {
    let dir = common::temp_dir("resolve-installed");
    let program = dir.join("installed-slicer");
    std::fs::write(&program, TOOL).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let mut s = spec();
    s.program = program;
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(dir.join("tools"), true, &fetch);
    let p = resolve(s, Some(&installer), &[release(&sha256(TOOL.as_bytes()))]).unwrap();
    assert_eq!(p.describe().version, "2.3.1");
    assert_eq!(fetch.calls.get(), 0);
}

#[test]
fn a_missing_tool_is_downloaded_when_a_release_is_known() {
    let fetch = FakeFetch::new(TOOL.as_bytes());
    let installer = Installer::new(tools_dir("resolve-download"), true, &fetch);
    let p = resolve(
        spec(),
        Some(&installer),
        &[release(&sha256(TOOL.as_bytes()))],
    )
    .unwrap();
    assert_eq!(p.describe().version, "2.3.1");
    assert_eq!(fetch.calls.get(), 1);
}

#[test]
fn a_missing_tool_with_no_way_to_get_it_is_reported() {
    let err = resolve(spec(), None, &[]).unwrap_err();
    assert!(
        err.to_string()
            .contains("fake-slicer-that-is-not-installed"),
        "{err}"
    );
}
