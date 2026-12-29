//! The HTTP transport to a machine's API.

use std::io::ErrorKind;
use std::time::Duration;

use serde_json::Value;
use ureq::http::{Request, Response};
use ureq::{Agent, AsSendBody, Body, SendBody};

use crate::digest_auth::{Challenge, Credentials};
use crate::{Transport, TransportError};

/// Largest response body the transport reads, such as a G-code file read
/// back after an upload.
const MAX_BODY: u64 = 1 << 30;

/// Talks to a machine's API over plain HTTP, as on a local network.
#[derive(Debug, Clone)]
pub struct HttpTransport {
    agent: Agent,
    base: String,
    api_key: Option<String>,
    digest: Option<Credentials>,
}

/// What a request carries.
enum Payload<'a> {
    None,
    Bytes {
        content_type: String,
        bytes: &'a [u8],
    },
}

/// A response, read whole.
struct Answer {
    status: u16,
    challenge: Option<String>,
    body: Vec<u8>,
}

impl HttpTransport {
    /// Creates a transport for an API at `base_url`, such as
    /// `http://voron.local:7125`. `api_key` is sent as `X-Api-Key` when the
    /// API requires one. `timeout` bounds each request.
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
            digest: None,
        }
    }

    /// Creates a transport that answers HTTP digest challenges (RFC 7616,
    /// MD5) with a user name and password, as PrusaLink requires.
    pub fn with_digest(base_url: &str, user: &str, password: &str, timeout: Duration) -> Self {
        let mut transport = Self::new(base_url, None, timeout);
        transport.digest = Some(Credentials::new(user, password));
        transport
    }

    /// Sends a request. A request refused with a digest challenge had no
    /// effect, so it is sent once more with an answer to the challenge.
    fn send(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        payload: Payload<'_>,
    ) -> Result<Vec<u8>, TransportError> {
        let mut answer = self.send_once(method, path, headers, &payload)?;
        if answer.status == 401 {
            let challenge = answer.challenge.as_deref().and_then(Challenge::parse);
            if let (Some(credentials), Some(challenge)) = (self.digest.as_mut(), challenge) {
                credentials.accept(challenge);
                answer = self.send_once(method, path, headers, &payload)?;
            }
        }
        if answer.status >= 400 {
            return Err(TransportError::Status {
                code: answer.status,
                message: String::from_utf8_lossy(&answer.body).into_owned(),
            });
        }
        Ok(answer.body)
    }

    fn send_once(
        &mut self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        payload: &Payload<'_>,
    ) -> Result<Answer, TransportError> {
        let mut request = Request::builder()
            .method(method)
            .uri(format!("{}{path}", self.base));
        if let Some(key) = &self.api_key {
            request = request.header("X-Api-Key", key);
        }
        if let Some(authorization) = self
            .digest
            .as_mut()
            .and_then(|c| c.authorization(method, path))
        {
            request = request.header("Authorization", authorization);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let response = match payload {
            Payload::None => run(&self.agent, request.body(SendBody::none())),
            Payload::Bytes {
                content_type,
                bytes,
            } => {
                // A Content-Type among the headers, as on a hand-built
                // multipart body, wins over the payload's.
                let typed = headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case("content-type"));
                if !typed {
                    request = request.header("Content-Type", content_type);
                }
                run(&self.agent, request.body(*bytes))
            }
        };
        let mut response = response.map_err(classify)?;
        let status = response.status().as_u16();
        let challenge = response
            .headers()
            .get("www-authenticate")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| TransportError::NoAnswer(e.to_string()))?;
        Ok(Answer {
            status,
            challenge,
            body,
        })
    }
}

fn run<B: AsSendBody>(
    agent: &Agent,
    request: Result<Request<B>, ureq::http::Error>,
) -> Result<Response<Body>, ureq::Error> {
    agent.run(request.map_err(ureq::Error::Http)?)
}

impl Transport for HttpTransport {
    fn get(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        self.send("GET", path, &[], Payload::None)
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Vec<u8>, TransportError> {
        let body = body.to_string();
        self.send(
            "POST",
            path,
            &[],
            Payload::Bytes {
                content_type: "application/json".into(),
                bytes: body.as_bytes(),
            },
        )
    }

    fn upload(
        &mut self,
        endpoint: &str,
        fields: &[(&str, &str)],
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        let mut boundary = String::from("terramold-boundary");
        while contains(bytes, boundary.as_bytes()) {
            boundary.push('x');
        }
        let mut form = Vec::with_capacity(bytes.len() + 512);
        for (name, value) in fields {
            form.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
                )
                .as_bytes(),
            );
        }
        form.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\n\
                 Content-Type: application/octet-stream\r\n\r\n"
            )
            .as_bytes(),
        );
        form.extend_from_slice(bytes);
        form.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.send(
            "POST",
            endpoint,
            &[],
            Payload::Bytes {
                content_type: format!("multipart/form-data; boundary={boundary}"),
                bytes: &form,
            },
        )
    }

    fn put(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.send(
            "PUT",
            path,
            headers,
            Payload::Bytes {
                content_type: "application/octet-stream".into(),
                bytes,
            },
        )
    }

    fn post_bytes(
        &mut self,
        path: &str,
        headers: &[(&str, &str)],
        bytes: &[u8],
    ) -> Result<Vec<u8>, TransportError> {
        self.send(
            "POST",
            path,
            headers,
            Payload::Bytes {
                content_type: "application/octet-stream".into(),
                bytes,
            },
        )
    }

    fn delete(&mut self, path: &str) -> Result<Vec<u8>, TransportError> {
        self.send("DELETE", path, &[], Payload::None)
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Sorts failures into those where nothing reached the API and those
/// where the request may have been delivered.
fn classify(error: ureq::Error) -> TransportError {
    match error {
        ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::BadUri(_)
        | ureq::Error::Http(_)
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
