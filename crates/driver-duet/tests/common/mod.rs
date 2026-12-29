//! An in-memory RepRapFirmware that answers its HTTP requests like the
//! real firmware.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use terramold_driver_duet::{Transport, TransportError};

#[derive(Debug, Default)]
pub struct FakeDuet {
    pub files: BTreeMap<String, Vec<u8>>,
    pub password: Option<String>,
    pub connected: bool,
    pub status: String,
    pub file: Option<String>,
    pub position: u64,
    pub last_file: Option<String>,
    pub last_cancelled: bool,
    pub last_aborted: bool,
    pub gcodes: Vec<String>,
    pub requests: Vec<String>,
    pub reachable: bool,
    pub corrupt_next_upload: bool,
}

impl FakeDuet {
    pub fn new() -> Self {
        Self {
            status: "idle".into(),
            reachable: true,
            connected: true,
            ..Self::default()
        }
    }

    pub fn with_password(password: &str) -> Self {
        Self {
            password: Some(password.into()),
            connected: false,
            ..Self::new()
        }
    }

    /// The print reaches its end.
    pub fn finish(&mut self, cancelled: bool) {
        self.last_file = self.file.take();
        self.last_cancelled = cancelled;
        self.status = "idle".into();
    }

    fn json(value: Value) -> Result<Vec<u8>, TransportError> {
        Ok(value.to_string().into_bytes())
    }

    fn check(&mut self, path: &str) -> Result<(), TransportError> {
        self.requests.push(path.to_owned());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        if !self.connected && !path.starts_with("/rr_connect") {
            return Err(TransportError::Status {
                code: 401,
                message: String::new(),
            });
        }
        Ok(())
    }
}

/// The query parameters of a request, decoded.
pub fn query(path: &str) -> BTreeMap<String, String> {
    let Some((_, query)) = path.split_once('?') else {
        return BTreeMap::new();
    };
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (k.to_owned(), decode(v)))
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

impl Transport for FakeDuet {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        self.check(path)?;
        let q = query(path);
        let route = path.split('?').next().unwrap_or_default();
        match route {
            "/rr_connect" => {
                let ok = self
                    .password
                    .as_deref()
                    .is_none_or(|p| q.get("password").map(String::as_str) == Some(p));
                self.connected = ok;
                Self::json(json!({ "err": if ok { 0 } else { 1 } }))
            }
            "/rr_model" => match q.get("key").map(String::as_str) {
                Some("state") => {
                    Self::json(json!({ "key": "state", "result": { "status": self.status } }))
                }
                Some("job") => {
                    let size = self
                        .file
                        .as_ref()
                        .and_then(|f| self.files.get(f))
                        .map_or(0, Vec::len);
                    Self::json(json!({ "key": "job", "result": {
                        "file": { "fileName": self.file, "size": size },
                        "filePosition": self.position,
                        "lastFileName": self.last_file,
                        "lastFileCancelled": self.last_cancelled,
                        "lastFileAborted": self.last_aborted,
                    }}))
                }
                _ => Self::json(json!({ "result": null })),
            },
            "/rr_gcode" => {
                let code = q.get("gcode").cloned().unwrap_or_default();
                if let Some(rest) = code.strip_prefix("M32 ") {
                    let file = rest.trim_matches('"').to_owned();
                    if self.files.contains_key(&file) {
                        self.file = Some(file);
                        self.position = 0;
                        self.status = "processing".into();
                    }
                } else if code == "M25" && self.status == "processing" {
                    self.status = "paused".into();
                } else if code == "M24" && self.status == "paused" {
                    self.status = "processing".into();
                } else if code == "M0" && self.status == "paused" {
                    self.finish(true);
                }
                self.gcodes.push(code);
                Self::json(json!({ "buff": 255 }))
            }
            "/rr_download" => {
                let name = q.get("name").cloned().unwrap_or_default();
                self.files
                    .get(&name)
                    .cloned()
                    .ok_or(TransportError::Status {
                        code: 404,
                        message: String::new(),
                    })
            }
            _ => Err(TransportError::Status {
                code: 404,
                message: String::new(),
            }),
        }
    }

    fn post(&mut self, path: &str, _: &Value) -> Result<Vec<u8>, TransportError> {
        self.check(path)?;
        Err(TransportError::Status {
            code: 404,
            message: String::new(),
        })
    }

    fn upload(
        &mut self,
        path: &str,
        _: &[(&str, &str)],
        _: &str,
        _: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.check(path)?;
        Err(TransportError::Status {
            code: 404,
            message: String::new(),
        })
    }

    fn post_bytes(
        &mut self,
        path: &str,
        _: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.check(path)?;
        let q = query(path);
        let name = q.get("name").cloned().unwrap_or_default();
        let crc_ok = q
            .get("crc32")
            .is_some_and(|c| *c == format!("{:08x}", terramold_driver_duet::crc32(bytes)));
        let mut stored = bytes.to_vec();
        if self.corrupt_next_upload {
            self.corrupt_next_upload = false;
            stored.push(b'!');
        }
        self.files.insert(name, stored);
        Self::json(json!({ "err": if crc_ok { 0 } else { 1 } }))
    }
}
