//! The HTTP transport to a real Moonraker.

use std::io::ErrorKind;
use std::time::Duration;

use serde_json::Value;
use ureq::http::Response;
use ureq::{Agent, Body};

use crate::{Transport, TransportError};

/// Largest response body the transport reads, such as a G-code file read
/// back after an upload.
const MAX_BODY: u64 = 1 << 30;

/// Talks to Moonraker over plain HTTP, as on a local network.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    agent: Agent,
    base: String,
    api_key: Option<String>,
}

impl HttpTransport {
    /// Creates a transport for a Moonraker at `base_url`, such as
    /// `http://voron.local:7125`. `api_key` is sent as `X-Api-Key` when the
    /// instance requires one. `timeout` bounds each request.
    pub fn new(base_url: &str, api_key: Option<String>, timeout: Duration) -> Self {
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(timeout))
            .build()
            .into();
        Self {
            agent,
            base: base_url.trim_end_matches('/').to_owned(),
            api_key,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn with_key<B>(&self, request: ureq::RequestBuilder<B>) -> ureq::RequestBuilder<B> {
        match &self.api_key {
            Some(key) => request.header("X-Api-Key", key),
            None => request,
        }
    }
}

impl Transport for HttpTransport {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        let response = self.with_key(self.agent.get(self.url(path))).call();
        read(response)
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        let response = self
            .with_key(self.agent.post(self.url(path)))
            .content_type("application/json")
            .send(body.to_string());
        read(response)
    }

    fn upload(&mut self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, TransportError> {
        let (directory, file) = path.rsplit_once('/').unwrap_or(("", path));
        let mut boundary = String::from("terramold-boundary");
        while contains(bytes, boundary.as_bytes()) {
            boundary.push('x');
        }
        let mut form = Vec::with_capacity(bytes.len() + 512);
        for (name, value) in [("root", "gcodes"), ("path", directory)] {
            form.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        form.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        form.extend_from_slice(bytes);
        form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let response = self
            .with_key(self.agent.post(self.url("/server/files/upload")))
            .content_type(format!("multipart/form-data; boundary={boundary}"))
            .send(&form[..]);
        read(response)
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn read(response: Result<Response<Body>, ureq::Error>) -> Result<Vec<u8>, TransportError> {
    let mut response = response.map_err(classify)?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(|e| TransportError::NoAnswer(e.to_string()))?;
    if status >= 400 {
        return Err(TransportError::Status {
            code: status,
            message: String::from_utf8_lossy(&body).into_owned(),
        });
    }
    Ok(body)
}

/// Sorts failures into those where nothing reached Moonraker and those
/// where the request may have been delivered.
fn classify(error: ureq::Error) -> TransportError {
    match error {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::BadUri(_)
        | ureq::Error::Timeout(ureq::Timeout::Resolve | ureq::Timeout::Connect) => {
            TransportError::NotDelivered(error.to_string())
        }
        ureq::Error::Io(ref io)
            if matches!(
                io.kind(),
                ErrorKind::ConnectionRefused | ErrorKind::AddrNotAvailable
            ) =>
        {
            TransportError::NotDelivered(error.to_string())
        }
        other => TransportError::NoAnswer(other.to_string()),
    }
}
