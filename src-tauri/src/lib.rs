//! LuckyPlans on the desktop: the window, the stop keys and the calls between them.

mod account;
mod actions;
mod agent;
mod api;
mod controller;
mod input;
mod screen;
mod server;
mod sign;
mod tray;
mod update;

use account::{Account, AccountState, Keychain};
use actions::Action;
use agent::{Agent, AgentState, Order, ServerMind, Stage};
use controller::{ControlState, Controller};
use screen::{Capture, DisplayInfo, Frame};
use server::{Ping, Settings};
use sign::ScreenSign;
use std::{
    fs,
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tauri::{
    AppHandle, Emitter, Manager, RunEvent, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tray::Tray;
use update::{Mode, Published, UpdateState, Updater};

const STOP_SHORTCUT: &str = "Ctrl+Shift+F12";
const CONTROL_CHANGED: &str = "control-changed";
const ACCOUNT_CHANGED: &str = "account-changed";
const AGENT_CHANGED: &str = "agent-changed";
const UPDATE_CHANGED: &str = "update-changed";
/// Left by an update installed from the tray, so the new version starts there too.
const START_IN_TRAY: &str = "start-in-tray";
/// An older one is left over from an update that did not happen.
const START_IN_TRAY_FOR: Duration = Duration::from_secs(10 * 60);

/// The tray icon, once it is up. Without it, closing the window ends the app.
#[derive(Default)]
struct TrayCell(OnceLock<Tray>);

// Everything the window may ask, and nothing else. `(async)` keeps slow ones
// (a capture, a long text) off the window's thread.

#[tauri::command]
fn version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
fn get_server_url(settings: State<'_, Settings>) -> String {
    settings.server_url()
}

#[tauri::command(async)]
fn set_server_url(
    settings: State<'_, Settings>,
    account: State<'_, Arc<Account>>,
    controller: State<'_, Arc<Controller>>,
    url: &str,
) -> Result<String, String> {
    let before = settings.server_url();
    let after = settings.set_server_url(url)?;
    // A sign-in belongs to one server.
    if after != before {
        controller.stop();
        account.sign_out();
    }
    Ok(after)
}

#[tauri::command]
fn get_account(account: State<'_, Arc<Account>>) -> AccountState {
    account.state()
}

#[tauri::command(async)]
fn sign_in(
    settings: State<'_, Settings>,
    account: State<'_, Arc<Account>>,
    email: &str,
    password: &str,
) -> Result<(), String> {
    account.sign_in(&settings.server_url(), email, password)
}

#[tauri::command(async)]
fn sign_out(account: State<'_, Arc<Account>>, controller: State<'_, Arc<Controller>>) {
    // The agent works in the name of who is signed in.
    controller.stop();
    account.sign_out();
}

#[tauri::command(async)]
fn ping_server(settings: State<'_, Settings>) -> Ping {
    server::ping(&settings.server_url())
}

#[tauri::command(async)]
fn list_displays() -> Result<Vec<DisplayInfo>, String> {
    screen::list_displays()
}

#[tauri::command(async)]
fn capture(controller: State<'_, Arc<Controller>>, display_id: u32) -> Result<Capture, String> {
    // It would take the agent's capture away.
    if controller.state().agent {
        return Err("The agent is using the computer: stop it first.".to_owned());
    }
    // First, so a display that came since has the sign before anything is done there.
    controller.renew_sign();
    let (capture, frame) = screen::capture(display_id)?;
    controller.saw(frame);
    Ok(capture)
}

#[tauri::command]
fn get_control(controller: State<'_, Arc<Controller>>) -> ControlState {
    controller.state()
}

#[tauri::command(async)]
fn set_control_allowed(
    controller: State<'_, Arc<Controller>>,
    updater: State<'_, Arc<Updater>>,
    allowed: bool,
) -> Result<(), String> {
    if allowed {
        updater.note_use();
        controller.allow()
    } else {
        controller.stop();
        Ok(())
    }
}

#[tauri::command(async)]
fn run_action(
    controller: State<'_, Arc<Controller>>,
    action: serde_json::Value,
) -> Result<(), String> {
    controller.run(&Action::parse(action)?)
}

#[tauri::command]
fn get_agent(agent: State<'_, Arc<Agent>>) -> AgentState {
    agent.state()
}

#[tauri::command(async)]
fn start_agent(
    agent: State<'_, Arc<Agent>>,
    updater: State<'_, Arc<Updater>>,
    order: Order,
) -> Result<(), String> {
    updater.note_use();
    agent.start(&order)
}

// Updates: the window may only ask. The updater plugin's own commands are not
// in its capabilities, so it cannot download or install anything itself.

#[tauri::command]
fn get_update(updater: State<'_, Arc<Updater>>) -> UpdateState {
    updater.state()
}

#[tauri::command(async)]
fn check_update(updater: State<'_, Arc<Updater>>) -> UpdateState {
    updater.check(false);
    updater.state()
}

/// On Windows the app ends here, and the new version starts.
#[tauri::command(async)]
fn restart_to_update(updater: State<'_, Arc<Updater>>) -> Result<(), String> {
    updater.install(true)
}

/// Someone types or clicks in the window: an update must not close it now.
#[tauri::command]
fn note_use(updater: State<'_, Arc<Updater>>) {
    updater.note_use();
}

/// What this copy does about updates, by how it was installed.
fn update_mode() -> Mode {
    use tauri::utils::{config::BundleType, platform::bundle_type};
    match bundle_type() {
        Some(BundleType::Nsis) if cfg!(windows) => Mode::Install,
        Some(_) => Mode::Tell,
        None => Mode::Off,
    }
}

/// The screen, without our own window while the agent works on it.
struct Desktop(AppHandle);

impl Stage for Desktop {
    fn clear(&self) {
        if let Some(window) = self.0.get_webview_window("main") {
            let _ = window.hide();
        }
    }

    fn restore(&self) {
        bring_window(&self.0);
    }

    fn look(&self, display_id: u32) -> Result<(Capture, Frame), String> {
        screen::capture(display_id)
    }
}

fn bring_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The person opens the app (from the tray, or by starting it again): they
/// want it back from the agent, which must not use our window.
fn open_window(app: &AppHandle) {
    let controller = app.state::<Arc<Controller>>();
    if controller.state().agent {
        controller.stop();
    }
    app.state::<Arc<Updater>>().to_tray(false);
    bring_window(app);
}

/// The window's X with a tray icon: control and the agent stop, and the app
/// waits in the tray. Nothing acts while the window is closed.
fn close_to_tray(app: &AppHandle) {
    app.state::<Arc<Controller>>().stop();
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    app.state::<Arc<Updater>>().to_tray(true);
}

/// Quit from the tray: as closing the window without a tray.
fn quit(app: &AppHandle) {
    app.state::<Arc<Controller>>().stop();
    match app.get_webview_window("main") {
        // Ends the app in `run`, after a downloaded update is installed.
        Some(window) => {
            let _ = window.destroy();
        }
        None => app.exit(0),
    }
}

fn start_in_tray_file(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|folder| folder.join(START_IN_TRAY))
}

/// Whether an update just restarted the app from the tray. Read once.
fn take_start_in_tray(file: Option<&PathBuf>) -> bool {
    let Some(file) = file else { return false };
    let fresh = fs::metadata(file)
        .and_then(|meta| meta.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < START_IN_TRAY_FOR));
    let _ = fs::remove_file(file);
    fresh
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(Settings { file: app.path().app_config_dir()?.join("settings.json") });

    // No way to stop from the keyboard, no control.
    let stop = app.global_shortcut().on_shortcut(STOP_SHORTCUT, |app, _, event| {
        if event.state == ShortcutState::Pressed {
            app.state::<Arc<Controller>>().stop();
        }
    });
    let driver = stop
        .map_err(|_| format!("Another program uses {STOP_SHORTCUT}, the keys that stop control."))
        .and_then(|()| input::load());

    app.manage(TrayCell::default());
    let handle = app.handle().clone();
    app.manage(Controller::new(
        driver,
        Arc::new(ScreenSign::new(app.handle().clone())),
        STOP_SHORTCUT,
        Box::new(move |state| {
            if let Some(tray) = handle.state::<TrayCell>().0.get() {
                tray.show(state);
            }
            if let Err(err) = handle.emit(CONTROL_CHANGED, state) {
                eprintln!("The window was not told about a change: {err}");
            }
        }),
    ));

    let handle = app.handle().clone();
    let account = Account::new(
        Box::new(Keychain),
        Box::new(move |state| {
            if let Err(err) = handle.emit(ACCOUNT_CHANGED, state) {
                eprintln!("The window was not told about a change: {err}");
            }
        }),
    );
    app.manage(Arc::clone(&account));
    let server_url = app.state::<Settings>().server_url();
    let mind = ServerMind { account: Arc::clone(&account) };
    std::thread::spawn(move || account.resume(&server_url));

    let handle = app.handle().clone();
    app.manage(Agent::new(
        Arc::clone(&app.state::<Arc<Controller>>()),
        Box::new(mind),
        Box::new(Desktop(app.handle().clone())),
        Duration::from_millis(800),
        Box::new(move |state| {
            if let Err(err) = handle.emit(AGENT_CHANGED, state) {
                eprintln!("The window was not told about a change: {err}");
            }
        }),
    ));

    let handle = app.handle().clone();
    let agent = Arc::clone(&app.state::<Arc<Agent>>());
    let releases = Published::new(app.handle().clone())?;
    let updater = Updater::new(
        app.package_info().version.to_string(),
        update_mode(),
        Box::new(releases),
        Arc::clone(&app.state::<Arc<Controller>>()),
        Box::new(move || agent.running()),
        Box::new(move |state| {
            if let Err(err) = handle.emit(UPDATE_CHANGED, state) {
                eprintln!("The window was not told about a change: {err}");
            }
        }),
    );
    app.manage(Arc::clone(&updater));
    let marker = start_in_tray_file(app.handle());
    if let Some(file) = marker.clone() {
        updater.on_tray_restart(Box::new(move |restarting| {
            let _ = if restarting { fs::write(&file, b"") } else { fs::remove_file(&file) };
        }));
    }

    // Made here, after the state its page asks for.
    let in_tray = take_start_in_tray(marker.as_ref());
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("LuckyPlans")
        .inner_size(960.0, 760.0)
        .min_inner_size(640.0, 480.0)
        .visible(!in_tray)
        .on_navigation(is_our_page);
    let window = for_tests(window).build()?;

    let handlers = tray::Handlers {
        open: open_window,
        stop: |app| app.state::<Arc<Controller>>().stop(),
        quit,
    };
    match Tray::build(app.handle(), STOP_SHORTCUT, handlers) {
        Ok(tray) => {
            let _ = app.state::<TrayCell>().0.set(tray);
            updater.to_tray(in_tray);
        }
        Err(err) => {
            eprintln!("No tray icon ({err}): closing the window ends the app.");
            window.show()?;
        }
    }
    updater.start();
    Ok(())
}

/// Windows show our own pages only.
fn is_our_page(url: &tauri::Url) -> bool {
    url.scheme() == "tauri"
        || url.host_str() == Some("tauri.localhost")
        || (cfg!(debug_assertions) && url.host_str() == Some("localhost"))
}

type WindowBuilder<'a, M> = WebviewWindowBuilder<'a, tauri::Wry, M>;

/// The debugging port of the test build. Web views that share their data must
/// all have the same arguments, so every window goes through here.
#[cfg(all(windows, feature = "e2e"))]
fn for_tests<M: Manager<tauri::Wry>>(window: WindowBuilder<'_, M>) -> WindowBuilder<'_, M> {
    window.additional_browser_args("--remote-debugging-port=9333")
}

#[cfg(not(all(windows, feature = "e2e")))]
fn for_tests<M: Manager<tauri::Wry>>(window: WindowBuilder<'_, M>) -> WindowBuilder<'_, M> {
    window
}

/// Starts the app and returns when it quits.
///
/// # Panics
/// When the system cannot open a window at all.
pub fn run() {
    tauri::Builder::default()
        // First: a second copy would fight over the mouse and the stop keys.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| open_window(app)))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        // Used from the core only (update.rs); the window has no permission for it.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(setup)
        .invoke_handler(tauri::generate_handler![
            version,
            get_server_url,
            set_server_url,
            ping_server,
            get_account,
            sign_in,
            sign_out,
            list_displays,
            capture,
            get_control,
            set_control_allowed,
            run_action,
            get_agent,
            start_agent,
            get_update,
            check_update,
            restart_to_update,
            note_use
        ])
        .build(tauri::generate_context!())
        .expect("the app could not start")
        .run(|app, event| {
            let RunEvent::WindowEvent { label, event, .. } = event else { return };
            if label != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = &event
                && app.state::<TrayCell>().0.get().is_some()
            {
                api.prevent_close();
                close_to_tray(app);
            }
            // Without a tray, or on Quit. The sign has windows too, and they
            // would keep the app running, with no window to turn control off.
            if let WindowEvent::Destroyed = event {
                app.state::<Arc<Controller>>().stop();
                // A downloaded update installs now, without starting the app again.
                app.state::<Arc<Updater>>().install_at_exit();
                app.exit(0);
            }
        });
}
