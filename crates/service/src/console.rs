//! The local console: a small web page and a JSON status on this computer
//! only.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde::Serialize;
use tiny_http::{Header, Method, Response, Server};

/// What the console shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    /// Every configured machine.
    pub machines: Vec<MachineSummary>,
    /// Whether this computer is part of a Terramold account.
    pub account: Account,
    /// Whether people may pause, resume or cancel jobs from terramold.com.
    pub remote_control: bool,
}

/// Where this computer stands with a Terramold account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Account {
    /// Not part of an account: it only watches its machines.
    #[default]
    Unpaired,
    /// Waiting for the person to type `code` at `url`.
    Pairing {
        /// The code to type, such as `BCDF-GHJK`.
        code: String,
        /// The page with the code filled in.
        url: String,
    },
    /// Part of an account: it takes work from terramold.com.
    Paired,
    /// The last pairing did not finish.
    Failed {
        /// Why, for people.
        message: String,
    },
}

/// Something the console can ask the service to do.
pub type Action = Arc<dyn Fn() + Send + Sync>;

/// The header a request must carry to change anything. A web page cannot
/// send it without the console's consent, which it never gives.
pub const ACTION_HEADER: &str = "X-Terramold";

/// Whether `host`, the request's Host header, names this computer. Any
/// other name means a page reached the console by DNS rebinding.
fn local_host(host: Option<&str>) -> bool {
    let Some(host) = host else { return false };
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or_default()
    } else {
        host.rsplit_once(':').map_or(host, |(name, _)| name)
    };
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

/// One machine, as the console shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineSummary {
    /// Its name.
    pub name: String,
    /// Its firmware family.
    pub firmware: String,
    /// Whether the agent can reach it.
    pub connected: bool,
    /// Its phase, such as `Idle`.
    pub phase: String,
    /// Why it cannot be reached, or other news for people.
    pub message: Option<String>,
}

/// A running console.
pub struct Console {
    address: SocketAddr,
    server: Arc<Server>,
    worker: Option<JoinHandle<()>>,
}

impl Console {
    /// Starts the console on a loopback `address`, showing `status`.
    pub fn start(address: SocketAddr, status: Arc<Mutex<Status>>) -> io::Result<Self> {
        Self::start_with(address, status, None)
    }

    /// Starts the console like [`Console::start`]; asking it to pair this
    /// computer runs `pair`.
    pub fn start_with(
        address: SocketAddr,
        status: Arc<Mutex<Status>>,
        pair: Option<Action>,
    ) -> io::Result<Self> {
        if !address.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the console only listens on a loopback address",
            ));
        }
        let server = Arc::new(Server::http(address).map_err(io::Error::other)?);
        let address = server
            .server_addr()
            .to_ip()
            .ok_or_else(|| io::Error::other("the console has no IP address"))?;
        let serving = Arc::clone(&server);
        let worker = thread::spawn(move || {
            for request in serving.incoming_requests() {
                let snapshot = status.lock().map(|s| s.clone()).unwrap_or_default();
                let value = |name: &str| {
                    request
                        .headers()
                        .iter()
                        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                        .map(|h| h.value.as_str().to_owned())
                };
                let response = if !local_host(value("Host").as_deref()) {
                    refused()
                } else {
                    match (request.method(), request.url()) {
                        (Method::Get, "/api/status") => json(&snapshot),
                        (Method::Get, "/") => page(&snapshot),
                        (Method::Post, "/api/pair") => match (&pair, value(ACTION_HEADER)) {
                            (Some(pair), Some(_)) => {
                                pair();
                                Response::from_string("").with_status_code(202)
                            }
                            (None, Some(_)) => Response::from_string("").with_status_code(501),
                            (_, None) => refused(),
                        },
                        _ => Response::from_string("Not found").with_status_code(404),
                    }
                };
                let _ = request.respond(response);
            }
        });
        Ok(Self {
            address,
            server,
            worker: Some(worker),
        })
    }

    /// Where it listens.
    pub fn address(&self) -> SocketAddr {
        self.address
    }
}

impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Console")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn refused() -> Response<io::Cursor<Vec<u8>>> {
    Response::from_string("Forbidden").with_status_code(403)
}

fn header(value: &str) -> Header {
    Header::from_bytes("Content-Type", value).expect("static header is valid")
}

fn json(status: &Status) -> Response<io::Cursor<Vec<u8>>> {
    let body = serde_json::to_string(status).unwrap_or_else(|_| "{}".into());
    Response::from_string(body).with_header(header("application/json"))
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Styles for the console page: plain, readable, orange only on the mark.
const STYLE: &str = "\
:root{color-scheme:light dark;--line:#e4e4e7;--muted:#71717a}\
@media (prefers-color-scheme:dark){:root{--line:#3f3f46;--muted:#a1a1aa}}\
body{font:15px/1.5 system-ui,-apple-system,'Segoe UI',sans-serif;margin:0 auto;max-width:720px;padding:32px 20px}\
header{display:flex;align-items:center;gap:10px;margin-bottom:24px}\
.mark{width:14px;height:14px;border-radius:50%;background:#ff5a1f}\
h1{font-size:18px;font-weight:600;margin:0}\
ul{list-style:none;margin:0;padding:0;border:1px solid var(--line);border-radius:10px}\
li{display:grid;grid-template-columns:1fr auto;gap:2px 16px;padding:14px 16px}\
li+li{border-top:1px solid var(--line)}\
.name{font-weight:600}.firmware,.note{color:var(--muted);font-size:13px}\
.state{justify-self:end;font-size:13px;font-weight:500}\
.state::before{content:'';display:inline-block;width:8px;height:8px;border-radius:50%;margin-right:6px;background:#a1a1aa}\
.on .state::before{background:#16a34a}\
.note{grid-column:1/-1}\
.empty{color:var(--muted)}\
.account{display:flex;flex-wrap:wrap;align-items:center;gap:8px 12px;margin:0 0 20px}\
.code{font:600 17px ui-monospace,monospace;letter-spacing:.08em}\
button{font:inherit;font-weight:500;height:40px;padding:0 16px;border:0;border-radius:8px;background:#ff5a1f;color:#fff;cursor:pointer}";

fn page(status: &Status) -> Response<io::Cursor<Vec<u8>>> {
    let rows: String = if status.machines.is_empty() {
        "<p class=\"empty\">No machines yet.</p>".into()
    } else {
        let items: String = status
            .machines
            .iter()
            .map(|m| {
                let state = if m.connected {
                    m.phase.as_str()
                } else {
                    "Not connected"
                };
                let note = m
                    .message
                    .as_deref()
                    .map(|n| format!("<span class=\"note\">{}</span>", escape(n)))
                    .unwrap_or_default();
                format!(
                    "<li class=\"{}\"><span class=\"name\">{}</span>\
                     <span class=\"state\">{}</span>\
                     <span class=\"firmware\">{}</span>{note}</li>",
                    if m.connected { "on" } else { "off" },
                    escape(&m.name),
                    escape(state),
                    escape(&m.firmware),
                )
            })
            .collect();
        format!("<ul>{items}</ul>")
    };
    let account = match &status.account {
        Account::Paired => "<p class=\"account\">Connected to your Terramold account.</p>".into(),
        Account::Pairing { code, url } => format!(
            "<p class=\"account\">Type <strong class=\"code\">{}</strong> at \
             <a href=\"{url}\" target=\"_blank\" rel=\"noopener\">{}</a> to connect \
             this computer.</p>",
            escape(code),
            escape(url.split('?').next().unwrap_or(url)),
            url = escape(url),
        ),
        Account::Unpaired | Account::Failed { .. } => {
            let note = match &status.account {
                Account::Failed { message } => {
                    format!("<span class=\"note\">{}</span>", escape(message))
                }
                _ => String::new(),
            };
            format!(
                "<p class=\"account\"><button type=\"button\" onclick=\"\
                 fetch('/api/pair',{{method:'POST',headers:{{'{ACTION_HEADER}':'1'}}}})\
                 .then(()=>setTimeout(()=>location.reload(),1500))\">\
                 Connect to your account</button>{note}</p>"
            )
        }
    };
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Terramold</title><meta http-equiv=\"refresh\" content=\"5\">\
         <style>{STYLE}</style></head><body><header><span class=\"mark\"></span>\
         <h1>Terramold on this computer</h1></header>{account}{rows}</body></html>"
    );
    Response::from_string(body).with_header(header("text/html; charset=utf-8"))
}
