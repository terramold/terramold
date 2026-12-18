//! Pairing this computer with a person's Terramold account by a short code
//! (OAuth 2.0 Device Authorization Grant, RFC 8628).
//!
//! The agent asks the API for a code, shows it, and polls until the person
//! types it at terramold.com/ligar. The tokens it gets are kept in a file
//! only this user can read.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// The grant type an agent polls with.
pub const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Where pairing goes when nothing else is configured.
pub const DEFAULT_API: &str = "https://api.terramold.com";

/// Posts form-encoded requests and answers the status and body.
pub trait Form {
    /// Posts `fields` to `url`.
    fn post(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, String), String>;
}

/// Posts over HTTPS.
#[derive(Debug)]
pub struct HttpForm {
    agent: ureq::Agent,
}

impl Default for HttpForm {
    fn default() -> Self {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent }
    }
}

impl Form for HttpForm {
    fn post(&self, url: &str, fields: &[(&str, &str)]) -> Result<(u16, String), String> {
        let mut response = self
            .agent
            .post(url)
            .send_form(fields.iter().copied())
            .map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok((status, body))
    }
}

/// A pairing in progress: what to show the person and what to poll with.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pairing {
    /// Kept by the agent, never shown.
    pub device_code: String,
    /// Shown to the person, such as `BCDF-GHJK`.
    pub user_code: String,
    /// Where the person types the code.
    pub verification_uri: String,
    /// The same page with the code filled in, for a link or QR code.
    pub verification_uri_complete: String,
    /// How long the code works.
    #[serde(rename = "expires_in", with = "seconds")]
    pub expires_in: Duration,
    /// How long to wait between polls.
    #[serde(with = "seconds")]
    pub interval: Duration,
}

mod seconds {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer};

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        u64::deserialize(d).map(Duration::from_secs)
    }
}

/// What this computer holds once paired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Credential {
    /// The site this computer is in the person's account.
    pub site_id: String,
    /// The access token, good for an hour.
    pub access: String,
    /// The refresh token; each use gives a new one.
    pub refresh: String,
}

/// One answer of the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// The person has not typed the code yet.
    Pending,
    /// Poll five seconds less often from now on.
    SlowDown,
    /// The person said no.
    Denied,
    /// The code expired or was used.
    Expired,
    /// Paired.
    Paired(Credential),
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    site_id: String,
}

#[derive(Deserialize)]
struct OAuthError {
    error: String,
}

fn endpoint(api: &str, path: &str) -> String {
    format!("{}{path}", api.trim_end_matches('/'))
}

/// Asks the API for a code for the computer called `name`.
pub fn start(http: &dyn Form, api: &str, name: &str) -> Result<Pairing, String> {
    let url = endpoint(api, "/v1/terramold/sites/device_authorization");
    let (status, body) = http.post(&url, &[("name", name)])?;
    if status != 200 {
        return Err(format!("Terramold answered {status}: {body}"));
    }
    serde_json::from_str(&body).map_err(|e| format!("unexpected answer: {e}"))
}

fn tokens(status: u16, body: &str) -> Result<Result<Credential, String>, String> {
    if status == 200 {
        let t: Tokens =
            serde_json::from_str(body).map_err(|e| format!("unexpected answer: {e}"))?;
        return Ok(Ok(Credential {
            site_id: t.site_id,
            access: t.access_token,
            refresh: t.refresh_token,
        }));
    }
    if status == 400
        && let Ok(e) = serde_json::from_str::<OAuthError>(body)
    {
        return Ok(Err(e.error));
    }
    Err(format!("Terramold answered {status}: {body}"))
}

/// Asks once whether the person typed the code.
pub fn poll(http: &dyn Form, api: &str, device_code: &str) -> Result<Poll, String> {
    let url = endpoint(api, "/v1/terramold/sites/token");
    let (status, body) = http.post(
        &url,
        &[
            ("grant_type", DEVICE_CODE_GRANT),
            ("device_code", device_code),
        ],
    )?;
    match tokens(status, &body)? {
        Ok(credential) => Ok(Poll::Paired(credential)),
        Err(code) => match code.as_str() {
            "authorization_pending" => Ok(Poll::Pending),
            "slow_down" => Ok(Poll::SlowDown),
            "access_denied" => Ok(Poll::Denied),
            "expired_token" => Ok(Poll::Expired),
            other => Err(format!("Terramold refused: {other}")),
        },
    }
}

/// Waits for the person to answer `pairing`, sleeping with `sleep` between
/// polls, and returns the credential.
pub fn pair(
    http: &dyn Form,
    api: &str,
    pairing: &Pairing,
    sleep: &mut dyn FnMut(Duration),
) -> Result<Credential, String> {
    let mut interval = pairing.interval;
    let mut waited = Duration::ZERO;
    loop {
        sleep(interval);
        waited += interval;
        match poll(http, api, &pairing.device_code)? {
            Poll::Paired(credential) => return Ok(credential),
            Poll::Pending => {}
            Poll::SlowDown => interval += Duration::from_secs(5),
            Poll::Denied => return Err("The person said no. Nothing was paired.".into()),
            Poll::Expired => return Err("The code expired. Start pairing again.".into()),
        }
        if waited > pairing.expires_in + Duration::from_secs(60) {
            return Err("The code expired. Start pairing again.".into());
        }
    }
}

/// Trades a refresh token for new tokens.
pub fn refresh(http: &dyn Form, api: &str, refresh_token: &str) -> Result<Credential, String> {
    let url = endpoint(api, "/v1/terramold/sites/token");
    let (status, body) = http.post(
        &url,
        &[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ],
    )?;
    match tokens(status, &body)? {
        Ok(credential) => Ok(credential),
        Err(_) => Err("This computer is no longer paired. Pair it again.".into()),
    }
}

/// Reads the credential at `path`; a missing file means not paired.
pub fn load(path: &Path) -> Result<Option<Credential>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Writes the credential to `path`, readable by this user only.
pub fn save(path: &Path, credential: &Credential) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", path.display());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(fail)?;
    }
    let text = serde_json::to_string_pretty(credential).map_err(|e| e.to_string())?;
    let partial = path.with_extension("partial");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    {
        use std::io::Write;
        let mut file = options.open(&partial).map_err(fail)?;
        file.write_all(text.as_bytes()).map_err(fail)?;
    }
    std::fs::rename(&partial, path).map_err(fail)
}
