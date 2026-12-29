//! The menu the app shows for each state of the agent.

use crate::status::{Account, View};

/// What choosing an entry does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Ask the agent to pair this computer.
    Pair,
    /// Open a page in the browser.
    Open(String),
    /// Open the agent's local panel.
    OpenPanel,
    /// Look for machines plugged into this computer and add them. It only
    /// asks them who they are; nothing moves.
    FindMachines,
    /// Start the agent and keep it starting at login.
    StartAgent,
    /// Close the app; the agent keeps running.
    Quit,
}

/// One menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A line; without an action it is only shown.
    Item {
        /// What it says.
        label: String,
        /// What choosing it does.
        action: Option<Action>,
    },
    /// A thin line between groups.
    Separator,
}

/// The words the menu uses, in one language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Strings {
    /// Shown when the console does not answer.
    pub not_running: &'static str,
    /// Shown in the window while the agent starts.
    pub starting: &'static str,
    /// Starts the agent.
    pub start_agent: &'static str,
    /// Shown before pairing.
    pub unpaired: &'static str,
    /// Starts pairing.
    pub pair: &'static str,
    /// Precedes the pairing code.
    pub code: &'static str,
    /// Opens the pairing page; followed by its address.
    pub open: &'static str,
    /// Shown once paired.
    pub paired: &'static str,
    /// Shown when there are no machines.
    pub no_machines: &'static str,
    /// The phase of a machine the agent cannot reach.
    pub offline: &'static str,
    /// Looks for machines.
    pub find: &'static str,
    /// Opens the local panel.
    pub panel: &'static str,
    /// Closes the app.
    pub quit: &'static str,
}

const ENGLISH: Strings = Strings {
    not_running: "The agent is not running",
    starting: "Starting Terramold…",
    start_agent: "Start the agent",
    unpaired: "Not connected to an account",
    pair: "Connect to my account…",
    code: "Code to connect:",
    open: "Open",
    paired: "Connected to your account",
    no_machines: "No machines found",
    offline: "Not connected",
    find: "Find machines",
    panel: "Open the panel",
    quit: "Quit Terramold",
};

const PORTUGUESE: Strings = Strings {
    not_running: "O agente não está rodando",
    starting: "Iniciando o Terramold…",
    start_agent: "Iniciar o agente",
    unpaired: "Não ligado a uma conta",
    pair: "Ligar à minha conta…",
    code: "Código para ligar:",
    open: "Abrir",
    paired: "Ligado à sua conta",
    no_machines: "Nenhuma máquina encontrada",
    offline: "Sem conexão",
    find: "Procurar máquinas",
    panel: "Abrir o painel",
    quit: "Sair do Terramold",
};

impl Strings {
    /// The words for a locale such as `pt-BR` or `pt_BR.UTF-8`; English
    /// for any language the app does not speak yet.
    pub fn for_locale(locale: &str) -> Self {
        let language = locale
            .split(['-', '_', '.'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match language.as_str() {
            "pt" => PORTUGUESE,
            _ => ENGLISH,
        }
    }
}

fn item(label: impl Into<String>, action: Option<Action>) -> Entry {
    Entry::Item {
        label: label.into(),
        action,
    }
}

/// The menu for `view`, in the words of `s`.
pub fn entries(view: &View, s: &Strings) -> Vec<Entry> {
    let mut menu = Vec::new();
    match view {
        View::Unreachable => {
            menu.push(item(s.not_running, None));
            menu.push(item(s.start_agent, Some(Action::StartAgent)));
        }
        View::Running(status) => {
            match &status.account {
                Account::Unpaired => {
                    menu.push(item(s.unpaired, None));
                    menu.push(item(s.pair, Some(Action::Pair)));
                }
                Account::Failed { message } => {
                    menu.push(item(message.clone(), None));
                    menu.push(item(s.pair, Some(Action::Pair)));
                }
                Account::Pairing { code, url } => {
                    menu.push(item(format!("{} {code}", s.code), None));
                    let page = url
                        .split_once("://")
                        .map_or(url.as_str(), |(_, rest)| rest)
                        .split('?')
                        .next()
                        .unwrap_or_default();
                    menu.push(item(
                        format!("{} {page}", s.open),
                        Some(Action::Open(url.clone())),
                    ));
                }
                Account::Paired => menu.push(item(s.paired, None)),
            }
            menu.push(Entry::Separator);
            if status.machines.is_empty() {
                menu.push(item(s.no_machines, None));
            }
            for machine in &status.machines {
                let phase = if machine.connected {
                    machine.phase.as_str()
                } else {
                    s.offline
                };
                menu.push(item(format!("{} · {phase}", machine.name), None));
            }
            menu.push(item(s.find, Some(Action::FindMachines)));
            menu.push(Entry::Separator);
            menu.push(item(s.panel, Some(Action::OpenPanel)));
        }
    }
    menu.push(item(s.quit, Some(Action::Quit)));
    menu
}
