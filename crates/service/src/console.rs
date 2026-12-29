//! The local console: a small web page and a JSON status on this computer
//! only.

use std::io::{self, Read};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use serde::{Deserialize, Serialize};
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
    /// The name people know this computer by.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub computer: String,
    /// What each busy machine is making.
    pub jobs: Vec<JobSummary>,
    /// The Batches this computer makes, newest work from terramold.com.
    pub batches: Vec<BatchSummary>,
    /// Things a person must do at a machine.
    pub tasks: Vec<TaskSummary>,
}

/// What one machine is making.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JobSummary {
    /// The machine's name.
    pub machine: String,
    /// What people call the work.
    pub title: String,
    /// From 0 to 100.
    pub progress: f64,
}

/// A Batch, as the workshop window shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BatchSummary {
    /// Its name.
    pub name: String,
    /// The Parts it makes, by name.
    pub title: String,
    /// Its phase in lowercase, such as `running`.
    pub phase: String,
    /// Copies asked for.
    pub requested: u32,
    /// Copies made.
    pub made: u32,
    /// Copies being made.
    pub running: u32,
    /// Copies that failed.
    pub failed: u32,
}

/// Sums a Batch over its Parts.
pub fn batch_summary(batch: &terramold_batch::Batch) -> BatchSummary {
    let items = &batch.status.items;
    let sum = |f: fn(&terramold_batch::ItemStatus) -> u32| items.iter().map(f).sum();
    BatchSummary {
        name: batch.name.clone(),
        title: batch
            .items
            .iter()
            .map(|i| i.part.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        phase: format!("{:?}", batch.status.phase).to_lowercase(),
        requested: sum(|i| i.requested),
        made: sum(|i| i.made),
        running: sum(|i| i.running),
        failed: sum(|i| i.failed),
    }
}

/// Something a person must do at a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskSummary {
    /// Stable key.
    pub key: String,
    /// The machine's name.
    pub machine: String,
    /// What to do.
    pub text: String,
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

/// Turns remote control on (`true`) or off for this site.
pub type RemoteControl = Arc<dyn Fn(bool) -> Result<(), String> + Send + Sync>;

/// Lists the adapter boards on the local network.
pub type FindAdapters = Arc<dyn Fn() -> Vec<crate::adapters::Found> + Send + Sync>;

/// Claims the board at a host and port and adds its machine; gives the
/// machine's name.
pub type ClaimAdapter =
    Arc<dyn Fn(&str, u16) -> Result<String, crate::adapters::ClaimError> + Send + Sync>;

/// What this computer may ask the console to do. Each action left out
/// answers 501.
#[derive(Default, Clone)]
pub struct Actions {
    /// Starts pairing.
    pub pair: Option<Action>,
    /// Turns remote control on or off.
    pub remote_control: Option<RemoteControl>,
    /// Lists adapter boards.
    pub find_adapters: Option<FindAdapters>,
    /// Claims an adapter board.
    pub claim_adapter: Option<ClaimAdapter>,
}

/// What `POST /api/adapters/claim` carries.
#[derive(Deserialize)]
struct BoardAddress {
    host: String,
    port: u16,
}

/// What `POST /api/remote-control` carries.
#[derive(Deserialize)]
struct RemoteChoice {
    allowed: bool,
}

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
        Self::start_with_actions(address, status, pair, None)
    }

    /// Starts the console like [`Console::start_with`]; this computer may
    /// also turn remote control on or off, which runs `remote_control`.
    pub fn start_with_actions(
        address: SocketAddr,
        status: Arc<Mutex<Status>>,
        pair: Option<Action>,
        remote_control: Option<RemoteControl>,
    ) -> io::Result<Self> {
        Self::start_full(
            address,
            status,
            Actions {
                pair,
                remote_control,
                ..Actions::default()
            },
        )
    }

    /// Starts the console with every action this computer may ask for.
    pub fn start_full(
        address: SocketAddr,
        status: Arc<Mutex<Status>>,
        actions: Actions,
    ) -> io::Result<Self> {
        let Actions {
            pair,
            remote_control,
            find_adapters,
            claim_adapter,
        } = actions;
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
            for mut request in serving.incoming_requests() {
                let snapshot = status.lock().map(|s| s.clone()).unwrap_or_default();
                let value = |name: &str| {
                    request
                        .headers()
                        .iter()
                        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                        .map(|h| h.value.as_str().to_owned())
                };
                let host = value("Host");
                let asked = value(ACTION_HEADER);
                let method = request.method().clone();
                let path = request.url().to_owned();
                let response = if !local_host(host.as_deref()) {
                    refused()
                } else {
                    match (&method, path.as_str()) {
                        (Method::Get, "/api/status") => json(&snapshot),
                        (Method::Get, "/") => page(&snapshot),
                        (Method::Post, "/api/pair") => match (&pair, &asked) {
                            (Some(pair), Some(_)) => {
                                pair();
                                Response::from_string("").with_status_code(202)
                            }
                            (None, Some(_)) => Response::from_string("").with_status_code(501),
                            (_, None) => refused(),
                        },
                        (Method::Get, "/api/adapters") => match &find_adapters {
                            Some(find) => json(&find()),
                            None => Response::from_string("").with_status_code(501),
                        },
                        (Method::Post, "/api/adapters/claim") => match (&claim_adapter, &asked) {
                            (_, None) => refused(),
                            (None, Some(_)) => Response::from_string("").with_status_code(501),
                            (Some(claim), Some(_)) => {
                                let mut body = String::new();
                                let board = request
                                    .as_reader()
                                    .take(1024)
                                    .read_to_string(&mut body)
                                    .ok()
                                    .and_then(|_| serde_json::from_str::<BoardAddress>(&body).ok());
                                match board {
                                    None => {
                                        Response::from_string("Send {\"host\": ..., \"port\": ...}")
                                            .with_status_code(400)
                                    }
                                    Some(board) => match claim(&board.host, board.port) {
                                        Ok(name) => json(&serde_json::json!({ "name": name })),
                                        Err(crate::adapters::ClaimError::PressTheButton) => {
                                            Response::from_string(
                                                "Press the button on the board, then try again",
                                            )
                                            .with_status_code(409)
                                        }
                                        Err(crate::adapters::ClaimError::Other(e)) => {
                                            Response::from_string(e).with_status_code(502)
                                        }
                                    },
                                }
                            }
                        },
                        (Method::Post, "/api/remote-control") => match (&remote_control, &asked) {
                            (_, None) => refused(),
                            (None, Some(_)) => Response::from_string("").with_status_code(501),
                            (Some(set), Some(_)) => {
                                let mut body = String::new();
                                let choice = request
                                    .as_reader()
                                    .take(1024)
                                    .read_to_string(&mut body)
                                    .ok()
                                    .and_then(|_| serde_json::from_str::<RemoteChoice>(&body).ok());
                                match choice {
                                    None => {
                                        Response::from_string("Send {\"allowed\": true} or false")
                                            .with_status_code(400)
                                    }
                                    Some(choice) => match set(choice.allowed) {
                                        Ok(()) => Response::from_string("").with_status_code(204),
                                        Err(e) => Response::from_string(e).with_status_code(500),
                                    },
                                }
                            }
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

fn json(value: &impl Serialize) -> Response<io::Cursor<Vec<u8>>> {
    let body = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    Response::from_string(body).with_header(header("application/json"))
}

/// The workshop window: one page that draws itself from `/api/status`.
const APP: &str = include_str!("console/app.html");

fn page(status: &Status) -> Response<io::Cursor<Vec<u8>>> {
    // The first answer rides in the page, so it shows at once. JSON in a
    // script element must not close it: every `<` is written escaped.
    let first = serde_json::to_string(status)
        .unwrap_or_else(|_| "null".into())
        .replace('<', "\\u003c");
    let body = APP.replace("/*STATUS*/", &first);
    Response::from_string(body).with_header(header("text/html; charset=utf-8"))
}
