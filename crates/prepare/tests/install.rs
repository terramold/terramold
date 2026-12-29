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

fn archived_release(format: &str, digest: &str, program: &str) -> Release {
    serde_json::from_value(serde_json::json!({
        "type": "example.com/fakeslicer",
        "version": "2.3.1",
        "url": "https://releases.example.com/fakeslicer-2.3.1.archive",
        "digest": digest,
        "archive": format,
        "fileName": program,
    }))
    .unwrap()
}

/// A zip holding `entries` as (path, contents, executable).
fn zip_of(entries: &[(&str, &str, bool)]) -> Vec<u8> {
    use std::io::Write;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut out);
    for (path, contents, executable) in entries {
        let mode = if *executable { 0o755 } else { 0o644 };
        let options = zip::write::SimpleFileOptions::default().unix_permissions(mode);
        zip.start_file(*path, options).unwrap();
        zip.write_all(contents.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    out.into_inner()
}

/// A gzip-compressed tar holding `entries` as (path, contents, executable).
fn tar_gz_of(entries: &[(&str, &str, bool)]) -> Vec<u8> {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(encoder);
    for (path, contents, executable) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(contents.len() as u64);
        header.set_mode(if *executable { 0o755 } else { 0o644 });
        // Written by hand so that unsafe names reach the archive unchanged.
        let name = &mut header.as_old_mut().name;
        name[..path.len()].copy_from_slice(path.as_bytes());
        header.set_cksum();
        tar.append(&header, contents.as_bytes()).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

#[test]
fn a_zip_release_is_unpacked_and_its_program_runs() {
    let bytes = zip_of(&[
        ("FakeSlicer/bin/fake-slicer", TOOL, true),
        ("FakeSlicer/resources/profiles.json", "{}", false),
    ]);
    let fetch = FakeFetch::new(&bytes);
    let installer = Installer::new(tools_dir("install-zip"), true, &fetch);
    let r = archived_release("zip", &sha256(&bytes), "FakeSlicer/bin/fake-slicer");
    let program = installer.install(&r).unwrap();
    assert!(program.ends_with("FakeSlicer/bin/fake-slicer"));
    assert!(
        program
            .with_file_name("../resources/profiles.json")
            .exists()
    );
    let mut spec = spec();
    spec.program = program;
    let preparer = terramold_prepare::CommandPreparer::new(spec).unwrap();
    assert_eq!(preparer.describe().version, "2.3.1");
}

#[test]
fn a_tar_gz_release_is_unpacked_once_and_reused() {
    let bytes = tar_gz_of(&[("fake-slicer-2.3.1/fake-slicer", TOOL, true)]);
    let fetch = FakeFetch::new(&bytes);
    let installer = Installer::new(tools_dir("install-tgz"), true, &fetch);
    let r = archived_release("tar.gz", &sha256(&bytes), "fake-slicer-2.3.1/fake-slicer");
    let first = installer.install(&r).unwrap();
    let second = installer.install(&r).unwrap();
    assert_eq!(first, second);
    assert_eq!(fetch.calls.get(), 1);
    assert_eq!(std::fs::read_to_string(&first).unwrap(), TOOL);
}

#[test]
fn an_archive_entry_that_leaves_the_tools_directory_is_refused() {
    let bytes = tar_gz_of(&[("../escaped", "x", false), ("tool/fake-slicer", TOOL, true)]);
    let dir = tools_dir("install-escape");
    let fetch = FakeFetch::new(&bytes);
    let installer = Installer::new(dir.clone(), true, &fetch);
    let r = archived_release("tar.gz", &sha256(&bytes), "tool/fake-slicer");
    let err = installer.install(&r).unwrap_err();
    assert!(matches!(err, InstallError::UnsafePath(_)), "{err}");
    assert!(!dir.join("../escaped").exists());
    assert!(
        !dir.join("example.com").exists(),
        "nothing half-unpacked is left"
    );
}

#[test]
fn an_archive_without_the_named_program_is_refused() {
    let bytes = zip_of(&[("FakeSlicer/readme.txt", "hello", false)]);
    let fetch = FakeFetch::new(&bytes);
    let installer = Installer::new(tools_dir("install-noprogram"), true, &fetch);
    let r = archived_release("zip", &sha256(&bytes), "FakeSlicer/bin/fake-slicer");
    let err = installer.install(&r).unwrap_err();
    assert!(matches!(err, InstallError::MissingProgram(_)), "{err}");
}

#[test]
fn a_program_path_inside_an_archive_must_stay_inside_it() {
    let bytes = zip_of(&[("tool", TOOL, true)]);
    let fetch = FakeFetch::new(&bytes);
    let installer = Installer::new(tools_dir("install-badprogram"), true, &fetch);
    let r = archived_release("zip", &sha256(&bytes), "../tool");
    assert!(matches!(
        installer.install(&r).unwrap_err(),
        InstallError::UnsafePath(_)
    ));
}
