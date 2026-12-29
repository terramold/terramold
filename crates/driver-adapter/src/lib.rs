//! A Terramold driver for a machine behind a Terramold adapter.
//!
//! The adapter, a small board on the machine's USB or serial port, keeps
//! the whole input and feeds the machine itself (see `terramold-adapter`).
//! This driver sends it the input before the attempt, starts the attempt
//! once and then only watches. Losing the network between the agent and
//! the adapter makes the attempt unknown to the agent but does not stop the
//! machine, and the agent finds the attempt again when the adapter answers.

use serde_json::{Value, json};
use terramold_adapter::wire;
use terramold_driver::{Description, Driver, DriverError, Observation, StagedInput, StartOutcome};
use terramold_driver_http::{Transport, TransportError};
use terramold_model::AttemptId;
use terramold_model::permit::StartPermit;

/// Why the adapter cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// The adapter did not answer.
    Unreachable(String),
    /// The adapter answered something this driver does not understand.
    Unexpected(String),
    /// Nobody pressed the adapter's button in the last minute.
    PressTheButton,
}

/// Claims the adapter for this computer with `key`, which the caller makes
/// from at least 32 random characters and keeps. A person must have pressed
/// the button on the adapter within the last minute.
pub fn claim(transport: &mut dyn Transport, key: &str) -> Result<(), ConnectError> {
    match transport.post("/v1/adapter/claim", &json!({ "key": key })) {
        Ok(_) => Ok(()),
        Err(TransportError::Status { code: 403, .. }) => Err(ConnectError::PressTheButton),
        Err(TransportError::Status { code, message }) => {
            Err(ConnectError::Unexpected(format!("{code}: {message}")))
        }
        Err(e) => Err(ConnectError::Unreachable(e.to_string())),
    }
}

/// A machine behind an adapter.
#[derive(Debug)]
pub struct AdapterDriver<T> {
    transport: T,
    description: Description,
}

fn json_of(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

fn driver_error(e: TransportError) -> DriverError {
    match e {
        TransportError::NotDelivered(_) | TransportError::NoAnswer(_) => DriverError::Unreachable,
        TransportError::Status { code: 503, .. } => DriverError::Unreachable,
        TransportError::Status { code: 422, .. } => DriverError::DigestMismatch,
        TransportError::Status { message, .. } => DriverError::Refused(message),
    }
}

impl<T: Transport> AdapterDriver<T> {
    /// Asks the adapter what it drives. `transport` must send the key the
    /// adapter was claimed with.
    pub fn connect(mut transport: T) -> Result<Self, ConnectError> {
        let about = transport
            .get("/v1/adapter")
            .map_err(|e| ConnectError::Unreachable(e.to_string()))?;
        let about = json_of(&about).map_err(ConnectError::Unexpected)?;
        let description =
            wire::parse_description(&about["driver"]).map_err(ConnectError::Unexpected)?;
        Ok(Self {
            transport,
            description,
        })
    }

    /// The transport, for tests.
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }

    fn control(&mut self, attempt: &AttemptId, action: &str) -> Result<(), DriverError> {
        let path = format!("/v1/adapter/attempts/{}/{action}", attempt.as_str());
        self.transport
            .post(&path, &json!({}))
            .map(drop)
            .map_err(driver_error)
    }
}

impl<T: Transport> Driver for AdapterDriver<T> {
    fn describe(&self) -> Description {
        self.description.clone()
    }

    fn observe(&mut self) -> Result<Observation, DriverError> {
        let body = self
            .transport
            .get("/v1/adapter/observation")
            .map_err(driver_error)?;
        let value = json_of(&body).map_err(DriverError::Refused)?;
        wire::parse_observation(&value).map_err(DriverError::Refused)
    }

    fn stage(&mut self, input: &StagedInput) -> Result<(), DriverError> {
        let path = format!("/v1/adapter/inputs/{}", input.name);
        self.transport
            .put(
                &path,
                &[
                    ("X-Terramold-Digest", input.digest.as_str()),
                    ("Content-Type", "application/octet-stream"),
                ],
                &input.bytes,
            )
            .map(drop)
            .map_err(driver_error)
    }

    fn start(&mut self, permit: &StartPermit, input: &str) -> StartOutcome {
        let body = json!({
            "attempt": permit.attempt().as_str(),
            "job": permit.job(),
            "input": input,
        });
        match self.transport.post("/v1/adapter/attempts", &body) {
            Ok(bytes) => {
                json_of(&bytes).map_or(StartOutcome::Indeterminate, |v| wire::parse_outcome(&v))
            }
            // Never reached the adapter: nothing can have started.
            Err(TransportError::NotDelivered(reason)) => StartOutcome::Rejected { reason },
            Err(TransportError::Status { code, message }) if code < 500 => {
                StartOutcome::Rejected { reason: message }
            }
            Err(_) => StartOutcome::Indeterminate,
        }
    }

    fn pause(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "pause")
    }

    fn resume(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "resume")
    }

    fn cancel(&mut self, attempt: &AttemptId) -> Result<(), DriverError> {
        self.control(attempt, "cancel")
    }
}
