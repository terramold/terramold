//! The event loop: a menu bar icon whose menu follows the agent.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use terramold_tray::icon::mark;
use terramold_tray::login;
use terramold_tray::menu::{Action, Entry, Strings, entries};
use terramold_tray::status::{Account, DEFAULT_CONSOLE, View, parse, safe_link};

/// What wakes the event loop.
enum UserEvent {
    /// The agent's latest status.
    Status(View),
    /// A menu entry was chosen.
    Menu(MenuEvent),
}

/// The icon's side in pixels: 18 points on a Retina menu bar.
const ICON_SIZE: u32 = 36;

/// How often the menu follows the agent.
const EVERY: Duration = Duration::from_secs(2);

/// Runs the app until the person quits it.
pub fn run() {
    let console = std::env::var("TERRAMOLD_CONSOLE").unwrap_or_else(|_| DEFAULT_CONSOLE.into());
    let strings = Strings::for_locale(&locale());
    if let Err(e) = install_at_login() {
        eprintln!("{e}");
    }

    #[allow(unused_mut, reason = "only macOS changes the event loop")]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        // A menu bar app: no Dock icon and no app menu.
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    }));
    let proxy = event_loop.create_proxy();
    let watched = console.clone();
    thread::spawn(move || {
        let http = http();
        loop {
            if proxy
                .send_event(UserEvent::Status(fetch(&http, &watched)))
                .is_err()
            {
                return;
            }
            thread::sleep(EVERY);
        }
    });

    let mut tray: Option<TrayIcon> = None;
    let mut actions: Vec<(MenuId, Action)> = Vec::new();
    let mut shown: Option<View> = None;
    let mut asked_to_pair = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                let first = View::Unreachable;
                tray = TrayIconBuilder::new()
                    .with_icon(icon())
                    .with_icon_as_template(true)
                    .with_tooltip("Terramold")
                    .with_menu(Box::new(build(&first, &strings, &mut actions)))
                    .build()
                    .map_err(|e| eprintln!("cannot show the menu bar icon: {e}"))
                    .ok();
                shown = Some(first);
            }
            Event::UserEvent(UserEvent::Status(view)) => {
                // Pairing was asked for here: open the page once its code is
                // ready, so the person only has to confirm.
                if asked_to_pair
                    && let View::Running(status) = &view
                    && let Account::Pairing { url, .. } = &status.account
                {
                    open(url);
                    asked_to_pair = false;
                }
                if shown.as_ref() != Some(&view) {
                    if let Some(tray) = &tray {
                        tray.set_menu(Some(Box::new(build(&view, &strings, &mut actions))));
                    }
                    shown = Some(view);
                }
            }
            Event::UserEvent(UserEvent::Menu(event)) => {
                let chosen = actions
                    .iter()
                    .find(|(id, _)| *id == event.id)
                    .map(|(_, action)| action.clone());
                match chosen {
                    Some(Action::Pair) => {
                        asked_to_pair = true;
                        let console = console.clone();
                        thread::spawn(move || {
                            let _ = http()
                                .post(format!("{console}/api/pair"))
                                .header("X-Terramold", "1")
                                .send_empty();
                        });
                    }
                    Some(Action::Open(url)) => open(&url),
                    Some(Action::OpenPanel) => open(&format!("{console}/")),
                    Some(Action::FindMachines) => {
                        thread::spawn(|| {
                            if let Err(e) = find_machines() {
                                eprintln!("{e}");
                            }
                        });
                    }
                    Some(Action::StartAgent) => {
                        if let Err(e) = start_agent() {
                            eprintln!("{e}");
                        }
                    }
                    Some(Action::Quit) => {
                        tray.take();
                        *control_flow = ControlFlow::Exit;
                    }
                    None => {}
                }
            }
            _ => {}
        }
    });
}

fn icon() -> Icon {
    Icon::from_rgba(mark(ICON_SIZE), ICON_SIZE, ICON_SIZE).expect("the mark has the right size")
}

/// The menu for `view`, remembering which entry does what.
fn build(view: &View, strings: &Strings, actions: &mut Vec<(MenuId, Action)>) -> Menu {
    actions.clear();
    let menu = Menu::new();
    for entry in entries(view, strings) {
        match entry {
            Entry::Separator => {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }
            Entry::Item { label, action } => {
                let item = MenuItem::new(label, action.is_some(), None);
                if let Some(action) = action {
                    actions.push((item.id().clone(), action));
                }
                let _ = menu.append(&item);
            }
        }
    }
    menu
}

fn http() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build()
        .into()
}

fn fetch(http: &ureq::Agent, console: &str) -> View {
    http.get(format!("{console}/api/status"))
        .call()
        .ok()
        .and_then(|mut answer| answer.body_mut().read_to_string().ok())
        .map_or(View::Unreachable, |body| parse(&body))
}

/// Opens `url` in the browser, if it is one the app may open.
fn open(url: &str) {
    if !safe_link(url) {
        return;
    }
    let opened = if cfg!(target_os = "macos") {
        Command::new("open").arg(url).spawn()
    } else {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
    };
    if let Err(e) = opened {
        eprintln!("cannot open {url}: {e}");
    }
}

/// The person's language, such as `pt_BR`.
fn locale() -> String {
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(name)
            && !value.is_empty()
            && value != "C"
            && value != "POSIX"
        {
            return value;
        }
    }
    if cfg!(target_os = "macos")
        && let Ok(output) = Command::new("defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
        && output.status.success()
    {
        return String::from_utf8_lossy(&output.stdout).trim().to_string();
    }
    String::new()
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "cannot tell where your home folder is".into())
}

/// The agent shipped with the app, or `None` for a build run by hand.
fn agent() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|tray| login::bundled(&tray))
}

/// Makes the app open at login and the agent run as a service, when the
/// app runs from its bundle. Does nothing for a build run by hand.
fn install_at_login() -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let (Some(agent), Ok(tray)) = (agent(), std::env::current_exe()) else {
        return Ok(());
    };
    let agents = home()?.join("Library/LaunchAgents");
    std::fs::create_dir_all(&agents).map_err(|e| e.to_string())?;
    let own = agents.join(format!("{}.plist", login::LABEL));
    let wanted = login::launch_agent(&tray);
    if std::fs::read_to_string(&own).ok().as_deref() != Some(wanted.as_str()) {
        std::fs::write(&own, wanted).map_err(|e| format!("{}: {e}", own.display()))?;
    }
    let service = agents.join("com.terramold.agent.plist");
    let current = std::fs::read_to_string(&service).unwrap_or_default();
    if !current.contains(&*agent.to_string_lossy()) {
        install_service(&agent)?;
    }
    Ok(())
}

fn install_service(agent: &Path) -> Result<(), String> {
    let status = Command::new(agent)
        .arg("install-service")
        .status()
        .map_err(|e| format!("cannot run the agent: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err("the agent could not install itself as a service".into())
    }
}

/// Asks the agent to look for machines on this computer's ports and
/// keep them, then restarts it so it watches them.
fn find_machines() -> Result<(), String> {
    let agent = agent().ok_or("cannot find the agent")?;
    let found = Command::new(&agent)
        .args(["discover", "--save"])
        .status()
        .map_err(|e| format!("cannot run the agent: {e}"))?;
    if !found.success() {
        return Err("looking for machines failed".into());
    }
    if cfg!(target_os = "macos") {
        let user = Command::new("id")
            .arg("-u")
            .output()
            .map_err(|e| e.to_string())?;
        let user = String::from_utf8_lossy(&user.stdout).trim().to_string();
        Command::new("launchctl")
            .args([
                "kickstart",
                "-k",
                &format!("gui/{user}/com.terramold.agent"),
            ])
            .status()
            .map_err(|e| format!("cannot restart the agent: {e}"))?;
    }
    Ok(())
}

/// Starts the agent: as a service on macOS, as a background program
/// elsewhere.
fn start_agent() -> Result<(), String> {
    let agent = agent()
        .or_else(|| {
            std::env::current_exe().ok().map(|tray| {
                tray.with_file_name(if cfg!(windows) {
                    "terramold.exe"
                } else {
                    "terramold"
                })
            })
        })
        .ok_or("cannot find the agent")?;
    if cfg!(target_os = "macos") {
        install_service(&agent)
    } else {
        Command::new(&agent)
            .arg("serve")
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("cannot start the agent: {e}"))
    }
}
