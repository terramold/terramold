//! The adapter's HTTP API, independent of any HTTP server.

use std::collections::HashMap;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use terramold_driver::{Driver, DriverError, StagedInput, StartOutcome};
use terramold_model::permit::StartPermit;
use terramold_model::{AttemptId, Conditions, Lease};

use crate::claim::{Claim, ClaimError};
use crate::detect::Firmware;
use crate::wire;

/// The largest input the adapter takes, in bytes. The serial driver keeps
/// an attempt's lines in memory, and the ESP32-S3 board has 8 MiB of PSRAM.
pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// The shortest key an agent may choose.
const MIN_KEY_LEN: usize = 32;

/// A request, as the HTTP server read it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    /// `GET`, `PUT` or `POST`.
    pub method: String,
    /// The path, without a query.
    pub path: String,
    /// Header names in lowercase, with their values.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// An answer for the HTTP server to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    /// The status code.
    pub status: u16,
    /// The JSON body, empty for `204`.
    pub body: Vec<u8>,
}

impl Response {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            body: value.to_string().into_bytes(),
        }
    }

    fn empty() -> Self {
        Self {
            status: 204,
            body: Vec::new(),
        }
    }

    fn error(status: u16, error: &str, message: &str) -> Self {
        Self::json(status, &json!({ "error": error, "message": message }))
    }

    /// The body as JSON, for tests and clients.
    pub fn value(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// What the adapter tells about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    /// The serial number printed on the board, such as `tma-01-7f3c`.
    pub serial: String,
    /// The firmware version.
    pub version: String,
    /// The machine's firmware, once recognised.
    pub firmware: Option<Firmware>,
}

/// One machine's driver, served to the agent that claimed the adapter.
#[derive(Debug)]
pub struct Adapter<D> {
    info: AdapterInfo,
    driver: D,
    claim: Claim,
    /// Every start asked for, with the outcome first given, so that a start
    /// sent again for the same attempt never reaches the machine twice.
    starts: HashMap<AttemptId, StartOutcome>,
}

impl<D: Driver> Adapter<D> {
    /// Serves `driver` with a claim restored from storage.
    pub fn new(info: AdapterInfo, driver: D, claim: Claim) -> Self {
        Self {
            info,
            driver,
            claim,
            starts: HashMap::new(),
        }
    }

    /// The claim, to store after it changes.
    pub fn claim(&self) -> &Claim {
        &self.claim
    }

    /// The button was pressed.
    pub fn press_button(&mut self, now: f64) {
        self.claim.press(now);
    }

    /// The driver, for the firmware's own use.
    pub fn driver_mut(&mut self) -> &mut D {
        &mut self.driver
    }

    /// Answers one request at `now` seconds on the adapter's clock.
    pub fn handle(&mut self, request: &Request, now: f64) -> Response {
        let segments: Vec<&str> = request.path.trim_matches('/').split('/').collect();
        let method = request.method.as_str();
        match (method, segments.as_slice()) {
            ("GET", ["v1", "adapter"]) => self.about(),
            ("POST", ["v1", "adapter", "claim"]) => self.take_claim(request, now),
            (_, ["v1", "adapter", ..]) if !self.authorised(request) => Response::error(
                401,
                "Unauthorized",
                "This adapter answers only the computer that claimed it.",
            ),
            ("GET", ["v1", "adapter", "observation"]) => match self.driver.observe() {
                Ok(o) => Response::json(200, &wire::observation(&o)),
                Err(e) => driver_error(&e),
            },
            ("PUT", ["v1", "adapter", "inputs", name]) => self.stage(name, request),
            ("POST", ["v1", "adapter", "attempts"]) => self.start(request),
            ("POST", ["v1", "adapter", "attempts", id, action]) => self.control(id, action),
            (_, ["v1", "adapter", ..]) => Response::error(404, "NotFound", "No such request."),
            _ => Response::error(404, "NotFound", "No such request."),
        }
    }

    fn about(&self) -> Response {
        let firmware = self
            .info
            .firmware
            .as_ref()
            .map(|f| json!({ "family": format!("{:?}", f.family), "name": f.name }));
        Response::json(
            200,
            &json!({
                "adapter": {
                    "serial": self.info.serial,
                    "version": self.info.version,
                    "claimed": self.claim.is_claimed(),
                    "firmware": firmware,
                },
                "driver": wire::description(&self.description()),
            }),
        )
    }

    /// The driver's description as the agent sees it through the adapter.
    /// The adapter keeps the whole input and feeds the machine itself, so
    /// for the agent the input runs onboard, and a start sent again for
    /// the same attempt is ignored.
    pub fn description(&self) -> terramold_driver::Description {
        let mut d = self.driver.describe();
        d.driver_type = format!("adapter/{}", d.driver_type);
        d.execution = terramold_driver::Execution::Onboard;
        d.idempotent_start = true;
        d
    }

    fn take_claim(&mut self, request: &Request, now: f64) -> Response {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let Some(key) = body["key"].as_str().filter(|k| k.len() >= MIN_KEY_LEN) else {
            return Response::error(400, "BadKey", "Send a key of at least 32 characters.");
        };
        match self.claim.claim(key, now) {
            Ok(()) => Response::empty(),
            Err(ClaimError::PressTheButton) => Response::error(
                403,
                "PressTheButton",
                "Press the button on the adapter, then try again within a minute.",
            ),
        }
    }

    fn authorised(&self, request: &Request) -> bool {
        request
            .header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .or_else(|| request.header("x-api-key"))
            .is_some_and(|key| self.claim.allows(key))
    }

    fn stage(&mut self, name: &str, request: &Request) -> Response {
        if request.body.len() > MAX_INPUT_BYTES {
            return Response::error(
                413,
                "InputTooLarge",
                "This adapter takes inputs of up to 4 MiB.",
            );
        }
        let Some(digest) = request.header("x-terramold-digest") else {
            return Response::error(400, "NoDigest", "Send the input's sha256 digest.");
        };
        let actual = format!("sha256:{}", hex::encode(Sha256::digest(&request.body)));
        if actual != digest {
            return Response::error(
                422,
                "DigestMismatch",
                "The input does not match its digest.",
            );
        }
        let input = StagedInput {
            name: name.to_owned(),
            digest: digest.to_owned(),
            bytes: request.body.clone(),
        };
        match self.driver.stage(&input) {
            Ok(()) => Response::empty(),
            Err(e) => driver_error(&e),
        }
    }

    fn start(&mut self, request: &Request) -> Response {
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let (Some(attempt), Some(job), Some(input)) = (
            body["attempt"].as_str(),
            body["job"].as_str(),
            body["input"].as_str(),
        ) else {
            return Response::error(400, "BadStart", "Send attempt, job and input.");
        };
        let attempt = AttemptId::from(attempt);
        if let Some(first) = self.starts.get(&attempt) {
            return Response::json(200, &wire::outcome(first));
        }
        // The agent checked the lease and the preconditions before it asked;
        // the adapter holds no lease of its own and only carries the permit
        // to the driver next to the machine.
        let lease = Lease {
            holder: format!("adapter/{}", self.info.serial),
            job: job.to_owned(),
        };
        let machine = self.info.serial.clone();
        let permit = match StartPermit::authorize(
            Some(&lease),
            job,
            &machine,
            &[],
            &Conditions::default(),
            attempt.clone(),
        ) {
            Ok(p) => p,
            Err(e) => return Response::error(409, "NotPermitted", &format!("{e:?}")),
        };
        let outcome = self.driver.start(&permit, input);
        self.starts.insert(attempt, outcome.clone());
        Response::json(200, &wire::outcome(&outcome))
    }

    fn control(&mut self, id: &str, action: &str) -> Response {
        let attempt = AttemptId::from(id);
        let result = match action {
            "pause" => self.driver.pause(&attempt),
            "resume" => self.driver.resume(&attempt),
            "cancel" => self.driver.cancel(&attempt),
            _ => return Response::error(404, "NotFound", "No such request."),
        };
        match result {
            Ok(()) => Response::empty(),
            Err(e) => driver_error(&e),
        }
    }
}

fn driver_error(e: &DriverError) -> Response {
    match e {
        DriverError::Unreachable => Response::error(
            503,
            "Unreachable",
            "The machine does not answer the adapter.",
        ),
        DriverError::Unsupported(op) => {
            Response::error(405, "Unsupported", &format!("{op:?} is not supported."))
        }
        DriverError::DigestMismatch => Response::error(
            422,
            "DigestMismatch",
            "The input does not match its digest.",
        ),
        DriverError::Refused(reason) => Response::error(409, "Refused", reason),
    }
}
