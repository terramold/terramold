//! Talking to terramold.com as a paired site (communities ADR 028): the
//! agent reports its machines, fetches the Batches people sent, and says
//! how each one goes. Every call carries the site's access token, which is
//! refreshed when it expires.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use terramold_batch::documents::{batch_from_document, part_from_document};
use terramold_batch::{Batch, Part};

use crate::pair::{self, Credential, Form};
use crate::remote::{Outcome, Poll, RemoteCommand};

/// Sends JSON requests with a bearer token.
pub trait Http {
    /// Sends `body` to `url` and answers the status and body.
    fn send(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), String>;
}

/// Sends over HTTPS.
#[derive(Debug)]
pub struct HttpJson {
    agent: ureq::Agent,
}

impl Default for HttpJson {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent }
    }
}

impl Http for HttpJson {
    fn send(
        &self,
        method: &str,
        url: &str,
        bearer: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), String> {
        let auth = format!("Bearer {bearer}");
        let json = body.map(Value::to_string).unwrap_or_default();
        let response = match method {
            "GET" => self.agent.get(url).header("Authorization", &auth).call(),
            "PUT" => self
                .agent
                .put(url)
                .header("Authorization", &auth)
                .content_type("application/json")
                .send(json.as_str()),
            "POST" => self
                .agent
                .post(url)
                .header("Authorization", &auth)
                .content_type("application/json")
                .send(json.as_str()),
            _ => return Err(format!("unsupported request {method}")),
        };
        let mut response = response.map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let text = response
            .body_mut()
            .with_config()
            .limit(16 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok((status, text))
    }
}

/// One machine, as the site shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MachineReport {
    /// Stable key within the site.
    pub key: String,
    /// Its name.
    pub name: String,
    /// `fdm`, `resin`, `laser` or `cnc`.
    pub process: String,
    /// The driver, such as `grbl`.
    pub driver: String,
    /// Its model, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its work volume in millimetres, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_mm: Option<Volume>,
    /// Its phase in lowercase, such as `idle`.
    pub state: String,
    /// Loaded materials.
    pub materials: Vec<Material>,
    /// What it is making.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<JobReport>,
}

/// A work volume.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Volume {
    /// Width.
    #[serde(serialize_with = "whole")]
    pub x: f64,
    /// Depth.
    #[serde(serialize_with = "whole")]
    pub y: f64,
    /// Height.
    #[serde(serialize_with = "whole")]
    pub z: f64,
}

/// Sends a number rounded to a whole one, as the site reads it.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn whole<S: serde::Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
    #[allow(clippy::cast_possible_truncation)]
    let rounded = value.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64;
    serializer.serialize_i64(rounded)
}

/// A loaded material.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Material {
    /// Its name, such as `PLA`.
    pub name: String,
    /// Its colour, such as `#ff5a1f`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// The Job a machine runs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobReport {
    /// The Job's name, so a command can name the job a person saw.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What people call it.
    pub title: String,
    /// From 0 to 100.
    #[serde(serialize_with = "whole")]
    pub progress: f64,
    /// When it should end, RFC 3339.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ends_at: Option<String>,
    /// Who paused it, while it is paused: `requester`, `operator`, `agent`
    /// or `machine`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pause: Option<String>,
}

/// Something a person must do at a machine.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TaskReport {
    /// Stable key.
    pub key: String,
    /// The machine.
    pub machine_key: String,
    /// What to do.
    pub text: String,
}

/// Everything the site shows about this computer.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Report {
    /// The machines.
    pub machines: Vec<MachineReport>,
    /// Open tasks.
    pub tasks: Vec<TaskReport>,
}

/// What people asked this site to make.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Work {
    /// Batches to make.
    pub batches: Vec<Batch>,
    /// The Parts they name.
    pub parts: Vec<Part>,
    /// Batches to cancel, by name.
    pub cancel: Vec<String>,
    /// Tasks a person marked done on the site, by key.
    pub done_tasks: Vec<String>,
    /// Documents the agent could not read, and why.
    pub refused: Vec<String>,
}

#[derive(Deserialize)]
struct WorkDoc {
    #[serde(default)]
    batches: Vec<Value>,
    #[serde(default)]
    parts: Vec<Value>,
    #[serde(default)]
    cancel: Vec<String>,
    #[serde(default)]
    done_tasks: Vec<String>,
}

#[derive(Deserialize)]
struct PollDoc {
    #[serde(default)]
    commands: Vec<Value>,
    #[serde(default)]
    work: bool,
    #[serde(default)]
    watched: bool,
}

/// The start of the error for a Batch that already ended on the site.
const ENDED: &str = "Terramold answered 409";

/// The start of the error for an endpoint terramold.com does not serve.
const NOT_SERVED: &str = "Terramold answered 404";

/// A paired site's connection to terramold.com.
pub struct Cloud<'a> {
    http: &'a dyn Http,
    form: &'a dyn Form,
    api: String,
    credential: Credential,
    credential_path: PathBuf,
}

impl std::fmt::Debug for Cloud<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cloud")
            .field("api", &self.api)
            .field("site", &self.credential.site_id)
            .finish_non_exhaustive()
    }
}

impl<'a> Cloud<'a> {
    /// Connects with `credential`, which is saved at `credential_path`
    /// whenever it is refreshed.
    pub fn new(
        http: &'a dyn Http,
        form: &'a dyn Form,
        api: &str,
        credential: Credential,
        credential_path: PathBuf,
    ) -> Self {
        Self {
            http,
            form,
            api: api.trim_end_matches('/').to_owned(),
            credential,
            credential_path,
        }
    }

    fn call(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<String, String> {
        let url = format!("{}{path}", self.api);
        let (mut status, mut text) = self
            .http
            .send(method, &url, &self.credential.access, body)?;
        if status == 401 {
            let fresh = pair::refresh(self.form, &self.api, &self.credential.refresh)?;
            pair::save(&self.credential_path, &fresh)?;
            self.credential = fresh;
            (status, text) = self
                .http
                .send(method, &url, &self.credential.access, body)?;
        }
        if (200..300).contains(&status) {
            Ok(text)
        } else {
            Err(format!("Terramold answered {status}: {text}"))
        }
    }

    /// Waits up to `wait` seconds for commands people sent (communities
    /// ADR 032). Answers `None` when terramold.com does not serve them yet,
    /// so the agent keeps its usual pace.
    pub fn commands(&mut self, wait: u64) -> Result<Option<Poll>, String> {
        let path = format!("/v1/terramold/site/commands?wait={}", wait.min(25));
        let text = match self.call("GET", &path, None) {
            Ok(text) => text,
            Err(e) if e.starts_with(NOT_SERVED) => return Ok(None),
            Err(e) => return Err(e),
        };
        let doc: PollDoc =
            serde_json::from_str(&text).map_err(|e| format!("unexpected answer: {e}"))?;
        let mut poll = Poll {
            work: doc.work,
            watched: doc.watched,
            ..Poll::default()
        };
        for c in doc.commands {
            match serde_json::from_value::<RemoteCommand>(c.clone()) {
                Ok(command) => poll.commands.push(command),
                Err(_) => {
                    if let Some(id) = c.get("id").and_then(Value::as_str) {
                        poll.unknown.push(id.to_owned());
                    }
                }
            }
        }
        Ok(Some(poll))
    }

    /// Says what the agent did with a command. A command that already has
    /// an answer keeps it, so its `409` counts as taken.
    pub fn answer(&mut self, id: &str, outcome: &Outcome) -> Result<(), String> {
        let path = format!("/v1/terramold/site/commands/{id}");
        let body = serde_json::json!({ "state": outcome.state(), "message": outcome.message() });
        match self.call("POST", &path, Some(&body)) {
            Err(e) if e.starts_with(ENDED) => Ok(()),
            other => other.map(drop),
        }
    }

    /// Replaces what the site shows about this computer.
    pub fn report(&mut self, report: &Report) -> Result<(), String> {
        let body = serde_json::to_value(report).map_err(|e| e.to_string())?;
        self.call("PUT", "/v1/terramold/site/report", Some(&body))
            .map(drop)
    }

    /// Fetches the work people sent.
    pub fn work(&mut self) -> Result<Work, String> {
        let text = self.call("GET", "/v1/terramold/site/work", None)?;
        let doc: WorkDoc =
            serde_json::from_str(&text).map_err(|e| format!("unexpected answer: {e}"))?;
        let mut work = Work {
            cancel: doc.cancel,
            done_tasks: doc.done_tasks,
            ..Work::default()
        };
        for b in &doc.batches {
            match batch_from_document(b) {
                Ok(batch) => work.batches.push(batch),
                Err(e) => work.refused.push(e),
            }
        }
        for p in &doc.parts {
            match part_from_document(p) {
                Ok(part) => work.parts.push(part),
                Err(e) => work.refused.push(e),
            }
        }
        Ok(work)
    }

    /// Says how a Batch goes, with a status in the specification's shape.
    /// A Batch that already ended on the site keeps its final state there,
    /// so its `409` answer counts as taken.
    pub fn update_batch(&mut self, name: &str, status: &Value) -> Result<(), String> {
        let path = format!("/v1/terramold/site/batches/{name}");
        match self.call("POST", &path, Some(status)) {
            Err(e) if e.starts_with(ENDED) => Ok(()),
            other => other.map(drop),
        }
    }
}
