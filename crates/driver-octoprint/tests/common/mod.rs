//! An in-memory OctoPrint that answers like its REST API.

#![allow(dead_code)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use terramold_driver_http::{Transport, TransportError};

/// How the fake fails a request it is told to fail.
#[derive(Debug, Clone)]
pub enum Failure {
    NotDelivered,
    NoAnswerButApplied,
    NoAnswerNotApplied,
    Status(u16),
}

#[derive(Debug, Default)]
pub struct FakeOctoPrint {
    pub reachable: bool,
    pub connected: bool,
    pub printing: bool,
    pub paused: bool,
    pub error: bool,
    pub job: Option<String>,
    pub completion: Option<f64>,
    pub files: BTreeMap<String, Vec<u8>>,
    /// Whether the last print of each file succeeded.
    pub history: BTreeMap<String, bool>,
    pub requests: Vec<String>,
    pub failures: BTreeMap<String, Failure>,
    pub corrupt_next_upload: bool,
    /// Name the 1.x API uses for print history; 2.0 uses `print`.
    pub history_key: &'static str,
}

fn status(code: u16, message: &str) -> TransportError {
    TransportError::Status {
        code,
        message: message.to_owned(),
    }
}

impl FakeOctoPrint {
    pub fn new() -> Self {
        Self {
            reachable: true,
            connected: true,
            history_key: "prints",
            ..Self::default()
        }
    }

    /// Fails the next request to `route`, written as `METHOD path`.
    pub fn fail(&mut self, route: &str, failure: Failure) {
        self.failures.insert(route.to_owned(), failure);
    }

    pub fn count(&self, route: &str) -> usize {
        self.requests.iter().filter(|r| r.as_str() == route).count()
    }

    fn busy(&self) -> bool {
        self.printing || self.paused
    }

    fn operational(&self) -> bool {
        self.connected && !self.error
    }

    /// Someone starts a print at the printer or in OctoPrint's own interface.
    pub fn local_print(&mut self, path: &str) {
        self.job = Some(path.to_owned());
        self.printing = true;
        self.paused = false;
        self.completion = Some(0.0);
    }

    pub fn finish(&mut self, success: bool) {
        self.printing = false;
        self.paused = false;
        if success {
            self.completion = Some(100.0);
        }
        if let Some(job) = &self.job {
            self.history.insert(job.clone(), success);
        }
    }

    pub fn fault(&mut self) {
        self.finish(false);
        self.error = true;
    }

    /// Records a request as `METHOD path` and applies a failure set for it.
    fn check(&mut self, method: &str, route: &str) -> Result<Option<Failure>, TransportError> {
        let route = format!("{method} {route}");
        let route = route.as_str();
        self.requests.push(route.to_owned());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        match self.failures.remove(route) {
            Some(Failure::NotDelivered) => Err(TransportError::NotDelivered("refused".into())),
            Some(Failure::NoAnswerNotApplied) => Err(TransportError::NoAnswer("timed out".into())),
            Some(Failure::Status(code)) => Err(status(code, "failed")),
            other => Ok(other),
        }
    }

    fn after(applied: Option<Failure>, body: Vec<u8>) -> Result<Vec<u8>, TransportError> {
        match applied {
            Some(Failure::NoAnswerButApplied) => Err(TransportError::NoAnswer("timed out".into())),
            _ => Ok(body),
        }
    }

    fn json(value: Value) -> Vec<u8> {
        value.to_string().into_bytes()
    }
}

impl Transport for FakeOctoPrint {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let route = path.split('?').next().unwrap().to_owned();
        let applied = self.check("GET", &route)?;
        if route == "/api/version" {
            return Self::after(
                applied,
                Self::json(json!({"api": "0.1", "server": "1.11.2"})),
            );
        }
        if route == "/api/printer" {
            if !self.connected {
                return Err(status(409, "Printer is not operational"));
            }
            let text = if self.error {
                "Error"
            } else if self.paused {
                "Paused"
            } else if self.printing {
                "Printing"
            } else {
                "Operational"
            };
            let body = json!({"state": {"text": text, "flags": {
                "operational": self.operational(),
                "printing": self.printing,
                "paused": self.paused,
                "pausing": false,
                "cancelling": false,
                "error": self.error,
                "ready": self.operational() && !self.busy(),
                "closedOrError": self.error
            }}});
            return Self::after(applied, Self::json(body));
        }
        if route == "/api/job" {
            let file = match &self.job {
                Some(path) => json!({
                    "name": path.rsplit('/').next().unwrap(),
                    "path": path,
                    "origin": "local"
                }),
                None => json!({"name": null, "path": null, "origin": null}),
            };
            let body = json!({
                "job": {"file": file},
                "progress": {"completion": self.completion},
                "state": "Operational"
            });
            return Self::after(applied, Self::json(body));
        }
        if let Some(file) = route.strip_prefix("/api/files/local/") {
            if !self.files.contains_key(file) {
                return Err(status(404, "File not found"));
            }
            let mut body =
                json!({"name": file.rsplit('/').next().unwrap(), "path": file, "origin": "local"});
            if let Some(success) = self.history.get(file) {
                body[self.history_key] = json!({
                    "success": u32::from(*success),
                    "failure": u32::from(!*success),
                    "last": {"date": 1, "success": success}
                });
            }
            return Self::after(applied, Self::json(body));
        }
        if let Some(file) = route.strip_prefix("/downloads/files/local/") {
            return match self.files.get(file) {
                Some(bytes) => Self::after(applied, bytes.clone()),
                None => Err(status(404, "File not found")),
            };
        }
        Err(status(404, &format!("no route {route}")))
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        let applied = self.check("POST", path)?;
        if path == "/api/job" {
            if !self.busy() {
                return Err(status(409, "No active print job"));
            }
            match (body["command"].as_str(), body["action"].as_str()) {
                (Some("pause"), Some("pause")) => {
                    self.printing = false;
                    self.paused = true;
                }
                (Some("pause"), Some("resume")) => {
                    self.printing = true;
                    self.paused = false;
                }
                (Some("cancel"), None) => self.finish(false),
                other => panic!("unexpected job command {other:?}"),
            }
            return Self::after(applied, Vec::new());
        }
        if let Some(file) = path.strip_prefix("/api/files/local/") {
            assert_eq!(body["command"], "select");
            assert_eq!(body["print"], true);
            if !self.files.contains_key(file) {
                return Err(status(404, "File not found"));
            }
            if self.busy() || !self.operational() {
                return Err(status(409, "Printer is not ready"));
            }
            self.local_print(file);
            return Self::after(applied, Vec::new());
        }
        Err(status(404, &format!("no route {path}")))
    }

    fn upload(
        &mut self,
        endpoint: &str,
        fields: &[(&str, &str)],
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        assert_eq!(endpoint, "/api/files/local");
        let applied = self.check("POST", endpoint)?;
        let field = |name: &str| fields.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        assert_eq!(field("select"), Some("false"));
        assert_eq!(field("print"), Some("false"));
        let path = format!("{}/{file_name}", field("path").unwrap_or_default());
        if self.busy() && self.job.as_deref() == Some(path.as_str()) {
            return Err(status(409, "File is being printed"));
        }
        let mut stored = bytes.to_vec();
        if std::mem::take(&mut self.corrupt_next_upload) {
            stored.push(b'!');
        }
        self.files.insert(path, stored);
        Self::after(applied, Self::json(json!({"done": true})))
    }
}
