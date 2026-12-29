//! The agent's status, as its local console serves it.

use serde::Deserialize;

/// Where the console listens unless the site says otherwise.
pub const DEFAULT_CONSOLE: &str = "http://127.0.0.1:7878";

/// What the app knows about the agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// The console did not answer: the agent is not running.
    Unreachable,
    /// The agent answered with its status.
    Running(Status),
}

/// The agent's status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Status {
    /// Every configured machine.
    #[serde(default)]
    pub machines: Vec<Machine>,
    /// Where the computer stands with an account.
    #[serde(default)]
    pub account: Account,
}

/// One machine.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Machine {
    /// Its name.
    pub name: String,
    /// Its firmware family.
    pub firmware: String,
    /// Whether the agent can reach it.
    pub connected: bool,
    /// Its phase, such as `Idle`.
    pub phase: String,
    /// News for people.
    #[serde(default)]
    pub message: Option<String>,
}

/// Where the computer stands with a Terramold account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Account {
    /// Not part of an account.
    #[default]
    Unpaired,
    /// Waiting for the person to type `code` at `url`.
    Pairing {
        /// The code.
        code: String,
        /// The page with the code filled in.
        url: String,
    },
    /// Part of an account.
    Paired,
    /// The last pairing did not finish.
    Failed {
        /// Why.
        message: String,
    },
}

/// Reads a status answer; anything else means the agent is unreachable.
pub fn parse(body: &str) -> View {
    serde_json::from_str(body).map_or(View::Unreachable, View::Running)
}

/// Whether the app may open `url`: only terramold.com pages and this
/// computer's console, so a status that went wrong cannot send people
/// elsewhere.
pub fn safe_link(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    let secure = url.starts_with("https://");
    match host {
        "terramold.com" | "www.terramold.com" => secure,
        "127.0.0.1" | "localhost" => true,
        _ => false,
    }
}
