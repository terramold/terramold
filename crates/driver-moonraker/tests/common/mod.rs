//! An in-memory Moonraker that answers like the real API.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use terramold_driver_moonraker::{Transport, TransportError};

/// What a request does when the fake is told to fail it.
#[derive(Debug, Clone)]
pub enum Failure {
    NotDelivered,
    NoAnswerButApplied,
    NoAnswerNotApplied,
    Status(u16),
}

#[derive(Debug, Default)]
pub struct FakeMoonraker {
    pub files: BTreeMap<String, Vec<u8>>,
    pub klippy: String,
    pub state: String,
    pub filename: String,
    pub progress: f64,
    pub message: String,
    pub requests: Vec<String>,
    pub failures: BTreeMap<String, Failure>,
    pub reachable: bool,
    /// Bytes stored for the next upload instead of the ones sent.
    pub corrupt_next_upload: bool,
}

impl FakeMoonraker {
    pub fn new() -> Self {
        Self {
            klippy: "ready".into(),
            state: "standby".into(),
            reachable: true,
            ..Self::default()
        }
    }

    pub fn fail(&mut self, path: &str, failure: Failure) {
        self.failures.insert(path.to_owned(), failure);
    }

    pub fn count(&self, path: &str) -> usize {
        self.requests.iter().filter(|r| r.as_str() == path).count()
    }

    /// Someone starts a print at the printer itself.
    pub fn local_print(&mut self, filename: &str) {
        self.state = "printing".into();
        self.filename = filename.into();
        self.progress = 0.0;
    }

    pub fn finish(&mut self, state: &str) {
        self.state = state.into();
        if state == "complete" {
            self.progress = 1.0;
        }
    }

    fn check(&mut self, path: &str) -> Result<Option<Failure>, TransportError> {
        self.requests.push(path.to_owned());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        match self.failures.remove(path) {
            Some(Failure::NotDelivered) => {
                Err(TransportError::NotDelivered("connection refused".into()))
            }
            Some(Failure::NoAnswerNotApplied) => {
                Err(TransportError::NoAnswer("read timed out".into()))
            }
            Some(Failure::Status(code)) => Err(TransportError::Status {
                code,
                message: "refused".into(),
            }),
            other => Ok(other),
        }
    }

    fn reply(result: Value) -> Vec<u8> {
        json!({ "result": result }).to_string().into_bytes()
    }

    fn after(applied: Option<Failure>, bytes: Vec<u8>) -> Result<Vec<u8>, TransportError> {
        match applied {
            Some(Failure::NoAnswerButApplied) => {
                Err(TransportError::NoAnswer("read timed out".into()))
            }
            _ => Ok(bytes),
        }
    }
}

impl Transport for FakeMoonraker {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let route = path.split('?').next().unwrap().to_owned();
        let applied = self.check(&route)?;
        if route == "/printer/objects/query" {
            let body = Self::reply(json!({
                "eventtime": 1.0,
                "status": {
                    "webhooks": { "state": self.klippy, "state_message": "" },
                    "print_stats": {
                        "state": self.state,
                        "filename": self.filename,
                        "message": self.message
                    },
                    "virtual_sdcard": { "progress": self.progress }
                }
            }));
            return Self::after(applied, body);
        }
        if let Some(file) = route.strip_prefix("/server/files/gcodes/") {
            return match self.files.get(file) {
                Some(bytes) => Self::after(applied, bytes.clone()),
                None => Err(TransportError::Status {
                    code: 404,
                    message: "not found".into(),
                }),
            };
        }
        Err(TransportError::Status {
            code: 404,
            message: format!("no route {route}"),
        })
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        let applied = self.check(path)?;
        match path {
            "/server/files/copy" => {
                let source = body["source"].as_str().unwrap();
                let dest = body["dest"].as_str().unwrap();
                let source = source.strip_prefix("gcodes/").unwrap();
                let dest = dest.strip_prefix("gcodes/").unwrap().to_owned();
                let bytes = self
                    .files
                    .get(source)
                    .cloned()
                    .ok_or(TransportError::Status {
                        code: 404,
                        message: "no source".into(),
                    })?;
                self.files.insert(dest, bytes);
                Self::after(applied, Self::reply(json!({"action": "create_file"})))
            }
            "/printer/print/start" => {
                if matches!(self.state.as_str(), "printing" | "paused") {
                    return Err(TransportError::Status {
                        code: 400,
                        message: "Print already in progress".into(),
                    });
                }
                let filename = body["filename"].as_str().unwrap();
                if !self.files.contains_key(filename) {
                    return Err(TransportError::Status {
                        code: 400,
                        message: "file not found".into(),
                    });
                }
                self.local_print(filename);
                Self::after(applied, Self::reply(json!("ok")))
            }
            "/printer/print/pause" => {
                self.state = "paused".into();
                Self::after(applied, Self::reply(json!("ok")))
            }
            "/printer/print/resume" => {
                self.state = "printing".into();
                Self::after(applied, Self::reply(json!("ok")))
            }
            "/printer/print/cancel" => {
                self.state = "cancelled".into();
                Self::after(applied, Self::reply(json!("ok")))
            }
            other => Err(TransportError::Status {
                code: 404,
                message: format!("no route {other}"),
            }),
        }
    }

    fn upload(
        &mut self,
        endpoint: &str,
        fields: &[(&str, &str)],
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let applied = self.check(endpoint)?;
        let field = |name: &str| fields.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        assert_eq!(field("root"), Some("gcodes"));
        let path = format!("{}/{file_name}", field("path").unwrap_or_default());
        let path = path.as_str();
        let mut stored = bytes.to_vec();
        if std::mem::take(&mut self.corrupt_next_upload) {
            stored.push(b'!');
        }
        self.files.insert(path.to_owned(), stored);
        Self::after(
            applied,
            Self::reply(json!({"item": {"path": path, "root": "gcodes"}, "action": "create_file"})),
        )
    }
}
