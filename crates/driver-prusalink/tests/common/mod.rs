//! An in-memory PrusaLink that answers like its OpenAPI specification.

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

/// How the printer names the file of the current job.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Naming {
    /// `path` is the folder and `display_name` the long file name.
    #[default]
    Folder,
    /// `path` is the whole path, in short 8.3 names, with `display_path`
    /// and `display_name` in long names.
    ShortNames,
}

#[derive(Debug, Default)]
pub struct FakePrusaLink {
    pub reachable: bool,
    /// IDLE, BUSY, PRINTING, PAUSED, FINISHED, STOPPED, ERROR, ATTENTION or READY.
    pub printer: String,
    pub job: Option<(u32, String, String)>,
    pub progress: f64,
    pub next_job_id: u32,
    pub files: BTreeMap<String, Vec<u8>>,
    pub requests: Vec<String>,
    pub failures: BTreeMap<String, Failure>,
    pub corrupt_next_upload: bool,
    pub naming: Naming,
}

fn status(code: u16, message: &str) -> TransportError {
    TransportError::Status {
        code,
        message: message.to_owned(),
    }
}

impl FakePrusaLink {
    pub fn new() -> Self {
        Self {
            reachable: true,
            printer: "IDLE".into(),
            next_job_id: 41,
            ..Self::default()
        }
    }

    pub fn fail(&mut self, route: &str, failure: Failure) {
        self.failures.insert(route.to_owned(), failure);
    }

    pub fn count(&self, route: &str) -> usize {
        self.requests.iter().filter(|r| r.as_str() == route).count()
    }

    /// Starts printing a file, as the printer's own screen would.
    pub fn local_print(&mut self, file: &str) {
        self.next_job_id += 1;
        self.job = Some((self.next_job_id, file.to_owned(), "PRINTING".into()));
        self.printer = "PRINTING".into();
        self.progress = 0.0;
    }

    /// Ends the current job: FINISHED, STOPPED or ERROR.
    pub fn end(&mut self, state: &str) {
        if let Some(job) = self.job.as_mut() {
            job.2 = state.to_owned();
        }
        self.printer = state.into();
        if state == "FINISHED" {
            self.progress = 100.0;
        }
    }

    fn check(&mut self, method: &str, route: &str) -> Result<Option<Failure>, TransportError> {
        let route = format!("{method} {route}");
        self.requests.push(route.clone());
        if !self.reachable {
            return Err(TransportError::NotDelivered("connection refused".into()));
        }
        match self.failures.remove(&route) {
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

    fn busy(&self) -> bool {
        matches!(
            self.printer.as_str(),
            "PRINTING" | "PAUSED" | "BUSY" | "ATTENTION"
        )
    }

    fn job_file(&self, file: &str) -> Value {
        let (folder, name) = file.rsplit_once('/').unwrap_or(("", file));
        match self.naming {
            Naming::Folder => json!({
                "name": name,
                "display_name": name,
                "path": format!("/usb/{folder}"),
                "m_timestamp": 1
            }),
            Naming::ShortNames => json!({
                "name": "BRACKE~1.GCO",
                "display_name": name,
                "path": "/usb/TERRAM~1/ATTEMP~1/BRACKE~1.GCO",
                "display_path": format!("/usb/{folder}"),
                "m_timestamp": 1
            }),
        }
    }
}

impl Transport for FakePrusaLink {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let applied = self.check("GET", path)?;
        let body = match path {
            "/api/version" => json!({"api": "2.0.0", "server": "2.1.2"}),
            "/api/v1/status" => {
                let mut body = json!({"printer": {"state": self.printer}});
                if let Some((id, _, _)) = &self.job {
                    body["job"] = json!({"id": id, "progress": self.progress});
                }
                body
            }
            "/api/v1/job" => match &self.job {
                None => return Self::after(applied, Vec::new()),
                Some((id, file, state)) => json!({
                    "id": id,
                    "state": state,
                    "progress": self.progress,
                    "time_printing": 1,
                    "file": self.job_file(file)
                }),
            },
            _ => {
                if let Some(file) = path.strip_prefix("/api/v1/files/usb/") {
                    if !self.files.contains_key(file) {
                        return Err(status(404, "Not Found"));
                    }
                    json!({
                        "name": file.rsplit('/').next().unwrap(),
                        "type": "PRINT_FILE",
                        "refs": {"download": format!("/usb/{file}")}
                    })
                } else if let Some(file) = path.strip_prefix("/usb/") {
                    return match self.files.get(file) {
                        Some(bytes) => Self::after(applied, bytes.clone()),
                        None => Err(status(404, "Not Found")),
                    };
                } else {
                    return Err(status(404, &format!("no route {path}")));
                }
            }
        };
        Self::after(applied, body.to_string().into_bytes())
    }

    fn post(&mut self, path: &str, _body: &Value) -> Result<Vec<u8>, TransportError> {
        let applied = self.check("POST", path)?;
        let Some(file) = path.strip_prefix("/api/v1/files/usb/") else {
            return Err(status(404, "Not Found"));
        };
        if !self.files.contains_key(file) {
            return Err(status(404, "Not Found"));
        }
        if self.busy() || self.printer == "ERROR" {
            return Err(status(409, "Conflict"));
        }
        let file = file.to_owned();
        self.local_print(&file);
        Self::after(applied, Vec::new())
    }

    fn upload(
        &mut self,
        _endpoint: &str,
        _fields: &[(&str, &str)],
        _file_name: &str,
        _bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        panic!("PrusaLink uploads with PUT, not with a multipart form");
    }

    fn put(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let applied = self.check("PUT", path)?;
        let header = |name: &str| headers.iter().find(|(n, _)| *n == name).map(|(_, v)| *v);
        if let Some(file) = path.strip_prefix("/api/v1/files/usb/") {
            assert_eq!(
                header("Print-After-Upload"),
                Some("?0"),
                "never print on upload"
            );
            assert_eq!(header("Overwrite"), Some("?0"));
            if self.files.contains_key(file) {
                return Err(status(409, "Conflict"));
            }
            let mut stored = bytes.to_vec();
            if std::mem::take(&mut self.corrupt_next_upload) {
                stored.push(b'!');
            }
            self.files.insert(file.to_owned(), stored);
            return Self::after(applied, Vec::new());
        }
        let job_id = self.job.as_ref().map(|j| j.0);
        let (id, action) = path
            .strip_prefix("/api/v1/job/")
            .and_then(|r| r.split_once('/'))
            .ok_or_else(|| status(404, "Not Found"))?;
        if job_id != id.parse().ok() {
            return Err(status(404, "Not Found"));
        }
        let state = match (action, self.printer.as_str()) {
            ("pause", "PRINTING") => "PAUSED",
            ("resume", "PAUSED") => "PRINTING",
            _ => return Err(status(409, "Conflict")),
        };
        self.printer = state.into();
        if let Some(job) = self.job.as_mut() {
            job.2 = state.into();
        }
        Self::after(applied, Vec::new())
    }

    fn delete(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let applied = self.check("DELETE", path)?;
        let id = path
            .strip_prefix("/api/v1/job/")
            .and_then(|i| i.parse().ok());
        if self.job.as_ref().map(|j| j.0) != id || !self.busy() {
            return Err(status(409, "Conflict"));
        }
        self.end("STOPPED");
        Self::after(applied, Vec::new())
    }
}
