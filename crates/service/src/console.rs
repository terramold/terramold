//! The local console: a small web page and a JSON status on this computer
//! only.

use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde::Serialize;
use tiny_http::{Header, Response, Server};

/// What the console shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Status {
    /// Every configured machine.
    pub machines: Vec<MachineSummary>,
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
                let response = match request.url() {
                    "/api/status" => json(&snapshot),
                    "/" => page(&snapshot),
                    _ => Response::from_string("Not found").with_status_code(404),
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
.empty{color:var(--muted)}";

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
    let body = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Terramold</title><meta http-equiv=\"refresh\" content=\"5\">\
         <style>{STYLE}</style></head><body><header><span class=\"mark\"></span>\
         <h1>Terramold on this computer</h1></header>{rows}</body></html>"
    );
    Response::from_string(body).with_header(header("text/html; charset=utf-8"))
}
