//! HTTP transport and attempt file naming shared by Terramold drivers for
//! machines with a network API, such as Moonraker and OctoPrint.
//!
//! Drivers that run onboard files print one copy of the input per attempt,
//! named after the attempt by [`attempt_file`], so that they recognise an
//! attempt after a restart and never send a second start for it.

mod digest_auth;
mod http;

use serde_json::Value;
use terramold_model::AttemptId;
use thiserror::Error;

pub use http::HttpTransport;

/// Folder, relative to a machine's file root, that holds one file per attempt.
pub const ATTEMPTS_DIR: &str = "terramold/attempts/";

/// Folder, relative to a machine's file root, that holds staged inputs.
pub const STAGED_DIR: &str = "terramold/staged/";

/// A request that did not succeed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TransportError {
    /// The request never reached the machine's API, so it had no effect.
    #[error("the request was not delivered: {0}")]
    NotDelivered(String),
    /// The request may have reached the API, but no answer arrived.
    #[error("no answer: {0}")]
    NoAnswer(String),
    /// The API answered with an error status.
    #[error("the machine answered {code}: {message}")]
    Status {
        /// The HTTP status code.
        code: u16,
        /// The API's message.
        message: String,
    },
}

/// How a driver talks to a machine's HTTP API. [`HttpTransport`] is the
/// real one; tests use fakes.
pub trait Transport {
    /// Sends a GET request for a path with its query and returns the body.
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError>;

    /// Sends a POST request with a JSON body and returns the response body.
    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError>;

    /// Sends a `multipart/form-data` POST to `endpoint` with text `fields`
    /// and one file field named `file`.
    fn upload(
        &mut self,
        endpoint: &str,
        fields: &[(&str, &str)],
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError>;

    /// Sends a PUT request with a raw body and extra headers. APIs that do
    /// not use it need not implement it.
    fn put(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let _ = (headers, bytes);
        Err(unsupported("PUT", path))
    }

    /// Sends a POST request with a raw body and extra headers, as
    /// RepRapFirmware's upload expects. APIs that do not use it need not
    /// implement it.
    fn post_bytes(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let _ = (headers, bytes);
        Err(unsupported("POST", path))
    }

    /// Sends a DELETE request. APIs that do not use it need not implement it.
    fn delete(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        Err(unsupported("DELETE", path))
    }
}

fn unsupported(method: &str, path: &str) -> TransportError {
    TransportError::Status {
        code: 405,
        message: format!("{method} {path} is not supported by this transport"),
    }
}

/// The file an attempt prints, relative to the machine's file root.
/// Characters other than ASCII letters, digits, `.`, `_` and `-` are written
/// as `~` followed by two hexadecimal digits for each byte.
pub fn attempt_file(attempt: &AttemptId) -> String {
    format!("{ATTEMPTS_DIR}{}.gcode", encode_attempt(attempt))
}

/// The attempt that a file named by [`attempt_file`] belongs to, if any.
pub fn attempt_from_file(file: &str) -> Option<AttemptId> {
    decode_attempt(file.strip_prefix(ATTEMPTS_DIR)?.strip_suffix(".gcode")?)
}

/// Writes an attempt id with only ASCII letters, digits, `.`, `_`, `-` and
/// `~` escapes, so that it is safe in a file name on any machine.
pub fn encode_attempt(attempt: &AttemptId) -> String {
    let mut name = String::new();
    for byte in attempt.as_str().bytes() {
        if is_plain(byte) {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("~{byte:02X}"));
        }
    }
    name
}

/// Reads back an attempt id written by [`encode_attempt`].
pub fn decode_attempt(encoded: &str) -> Option<AttemptId> {
    let mut bytes = Vec::with_capacity(encoded.len());
    let mut chars = encoded.bytes();
    while let Some(byte) = chars.next() {
        if byte == b'~' {
            let hex = [chars.next()?, chars.next()?];
            let hex = std::str::from_utf8(&hex).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
        } else if is_plain(byte) {
            bytes.push(byte);
        } else {
            return None;
        }
    }
    String::from_utf8(bytes).ok().map(AttemptId::from)
}

/// The file a staged input is stored in, named after its `sha256:` digest.
pub fn staged_file(digest: &str) -> String {
    format!("{STAGED_DIR}{}.gcode", digest.trim_start_matches("sha256:"))
}

/// Splits a path into its folder and file name.
pub fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"._-".contains(&byte)
}
