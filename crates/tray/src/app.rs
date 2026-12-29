//! The event loop: a menu bar icon whose menu follows the agent.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use wry::{NewWindowResponse, WebView, WebViewBuilder};

use terramold_tray::icon::{mark, painted};
use terramold_tray::login;
use terramold_tray::menu::{Action, Entry, Strings, entries};
use terramold_tray::status::{Account, DEFAULT_CONSOLE, View, parse, safe_link};
use terramold_tray::supervisor::Supervisor;
use terramold_tray::window::waiting_page;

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

/// The brand orange, for a taskbar that does not tint icons.
const ORANGE: [u8; 3] = [0xff, 0x5a, 0x1f];

/// The agent this app started, where no service manager runs it.
static STARTED: Mutex<Option<Child>> = Mutex::new(None);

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
    let mut supervisor = Supervisor::default();
    // Opened by a person: show the window. Started at login: stay in the
    // menu bar until asked.
    let mut want_window = !std::env::args().any(|a| a == login::BACKGROUND);
    let mut window: Option<Workshop> = None;

    event_loop.run(move |event, target, control_flow| {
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
                if want_window {
                    want_window = false;
                    window = show(
                        target,
                        &console,
                        strings.starting,
                        shown.as_ref(),
                        window.take(),
                    );
                }
            }
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Closing the window keeps the app in the menu bar.
                window = None;
            }
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } => {
                window = show(
                    target,
                    &console,
                    strings.starting,
                    shown.as_ref(),
                    window.take(),
                )
            }
            Event::UserEvent(UserEvent::Status(view)) => {
                // Without a service manager, this app keeps the agent up.
                if supervises()
                    && agent().is_some()
                    && supervisor.observe(view != View::Unreachable, still_running())
                    && let Err(e) = spawn_agent()
                {
                    eprintln!("{e}");
                }
                // Pairing was asked for here: open the page once its code is
                // ready, so the person only has to confirm.
                if asked_to_pair
                    && let View::Running(status) = &view
                    && let Account::Pairing { url, .. } = &status.account
                {
                    open(url);
                    asked_to_pair = false;
                }
                // The window waits on its own page until the agent answers.
                if let Some(workshop) = &mut window {
                    workshop.follow(&console, strings.starting, &view);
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
                    Some(Action::OpenPanel) => {
                        window = show(
                            target,
                            &console,
                            strings.starting,
                            shown.as_ref(),
                            window.take(),
                        )
                    }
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
    let pixels = if !cfg!(target_os = "macos") {
        painted(ICON_SIZE, ORANGE)
    } else {
        mark(ICON_SIZE)
    };
    Icon::from_rgba(pixels, ICON_SIZE, ICON_SIZE).expect("the mark has the right size")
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
    } else if cfg!(target_os = "linux") {
        Command::new("xdg-open").arg(url).spawn()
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
    let tray = std::env::current_exe().ok()?;
    if cfg!(windows) {
        login::installed(&tray.to_string_lossy()).map(PathBuf::from)
    } else if cfg!(target_os = "linux") {
        login::packaged(&tray.to_string_lossy()).map(PathBuf::from)
    } else {
        login::bundled(&tray)
    }
}

/// Whether the agent this app started is still running.
fn still_running() -> bool {
    let mut started = STARTED.lock().unwrap_or_else(|e| e.into_inner());
    match started.as_mut().map(Child::try_wait) {
        Some(Ok(None)) => true,
        _ => {
            *started = None;
            false
        }
    }
}

/// A command for the agent that opens no console window.
fn quiet(agent: &Path) -> Command {
    #[allow(unused_mut, reason = "only Windows hides the window")]
    let mut command = Command::new(agent);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Starts the agent in the background and remembers it.
fn spawn_agent() -> Result<(), String> {
    let agent = agent().ok_or("cannot find the agent")?;
    let child = quiet(&agent)
        .arg("serve")
        .spawn()
        .map_err(|e| format!("cannot start the agent: {e}"))?;
    *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    Ok(())
}

/// Stops the agent this app started, so it starts again with new settings.
fn stop_started() {
    if let Some(mut child) = STARTED.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = child.kill();
        let _ = child.wait();
    }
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
    let found = quiet(&agent)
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
    } else if supervises() {
        stop_started();
        spawn_agent()?;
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
    } else if supervises() && self::agent().is_some() {
        if still_running() {
            return Ok(());
        }
        spawn_agent()
    } else {
        quiet(&agent)
            .arg("serve")
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("cannot start the agent: {e}"))
    }
}

/// Whether this app keeps the agent running itself: on Windows and Linux,
/// where no service manager runs it.
fn supervises() -> bool {
    !cfg!(target_os = "macos")
}

/// The workshop window and what it shows.
struct Workshop {
    window: Window,
    webview: WebView,
    /// Whether it shows the agent's console rather than the waiting page.
    on_console: bool,
}

impl Workshop {
    /// Moves to the console once it answers, and back to the waiting page
    /// when it stops.
    fn follow(&mut self, console: &str, starting: &str, view: &View) {
        let up = *view != View::Unreachable;
        let moved = if up && !self.on_console {
            self.webview.load_url(&format!("{console}/"))
        } else if !up && self.on_console {
            self.webview.load_html(&waiting_page(starting))
        } else {
            return;
        };
        match moved {
            Ok(()) => self.on_console = up,
            Err(e) => eprintln!("cannot change the window: {e}"),
        }
    }
}

/// The workshop window: brings back the open one, or opens it.
fn show(
    target: &EventLoopWindowTarget<UserEvent>,
    console: &str,
    starting: &str,
    view: Option<&View>,
    current: Option<Workshop>,
) -> Option<Workshop> {
    if let Some(workshop) = current {
        workshop.window.set_visible(true);
        workshop.window.set_focus();
        return Some(workshop);
    }
    let window = WindowBuilder::new()
        .with_title("Terramold")
        .with_inner_size(LogicalSize::new(1040.0, 760.0))
        .with_min_inner_size(LogicalSize::new(560.0, 480.0))
        .build(target)
        .map_err(|e| eprintln!("cannot open the window: {e}"))
        .ok()?;
    let on_console = matches!(view, Some(v) if *v != View::Unreachable);
    let home = format!("{console}/");
    let local = home.clone();
    let builder = if on_console {
        WebViewBuilder::new().with_url(&home)
    } else {
        WebViewBuilder::new().with_html(waiting_page(starting))
    };
    let builder = builder
        // Only the agent's own page shows in the window; other links open
        // in the browser.
        .with_navigation_handler(move |url| {
            // The waiting page loads as about:blank or a data address.
            if url.starts_with(&local) || url.starts_with("about:") || url.starts_with("data:") {
                true
            } else {
                open(&url);
                false
            }
        })
        .with_new_window_req_handler(|url, _| {
            open(&url);
            NewWindowResponse::Deny
        })
        .with_ipc_handler(|request| {
            if request.body() == "find-machines" {
                thread::spawn(|| {
                    if let Err(e) = find_machines() {
                        eprintln!("{e}");
                    }
                });
            }
        });
    #[cfg(target_os = "linux")]
    let built = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox()?)
    };
    #[cfg(not(target_os = "linux"))]
    let built = builder.build(&window);
    match built {
        Ok(webview) => Some(Workshop {
            window,
            webview,
            on_console,
        }),
        Err(e) => {
            eprintln!("cannot show the workshop: {e}");
            None
        }
    }
}
