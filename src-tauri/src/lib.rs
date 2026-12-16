//! LuckyPlans on the desktop: the window, the stop keys and the calls between them.

mod account;
mod actions;
mod api;
mod controller;
mod input;
mod screen;
mod server;

use account::{Account, AccountState, Keychain};
use actions::Action;
use controller::{ControlState, Controller};
use screen::{Capture, DisplayInfo};
use server::{Ping, Settings};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const STOP_SHORTCUT: &str = "Ctrl+Shift+F12";
const CONTROL_CHANGED: &str = "control-changed";
const ACCOUNT_CHANGED: &str = "account-changed";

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
    url: &str,
) -> Result<String, String> {
    let before = settings.server_url();
    let after = settings.set_server_url(url)?;
    // A sign-in belongs to one server.
    if after != before {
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
fn sign_out(account: State<'_, Arc<Account>>) {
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
    allowed: bool,
) -> Result<(), String> {
    controller.set_allowed(allowed)
}

#[tauri::command(async)]
fn run_action(
    controller: State<'_, Arc<Controller>>,
    action: serde_json::Value,
) -> Result<(), String> {
    controller.run(&Action::parse(action)?)
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(Settings { file: app.path().app_config_dir()?.join("settings.json") });

    // No way to stop from the keyboard, no control.
    let stop = app.global_shortcut().on_shortcut(STOP_SHORTCUT, |app, _, event| {
        if event.state == ShortcutState::Pressed {
            // Turning control off cannot fail.
            let _ = app.state::<Arc<Controller>>().set_allowed(false);
        }
    });
    let driver = stop
        .map_err(|_| format!("Another program uses {STOP_SHORTCUT}, the keys that stop control."))
        .and_then(|()| input::load());

    let handle = app.handle().clone();
    app.manage(Arc::new(Controller::new(
        driver,
        STOP_SHORTCUT,
        Box::new(move |state| {
            if let Err(err) = handle.emit(CONTROL_CHANGED, state) {
                eprintln!("The window was not told about a change: {err}");
            }
        }),
    )));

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
    std::thread::spawn(move || account.resume(&server_url));

    // Made here, after the state its page asks for.
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("LuckyPlans")
        .inner_size(960.0, 760.0)
        .min_inner_size(640.0, 480.0)
        // The window shows our own page only.
        .on_navigation(|url| {
            url.scheme() == "tauri"
                || url.host_str() == Some("tauri.localhost")
                || (cfg!(debug_assertions) && url.host_str() == Some("localhost"))
        });
    #[cfg(all(windows, feature = "e2e"))]
    let window = window.additional_browser_args("--remote-debugging-port=9333");
    window.build()?;
    Ok(())
}

/// Starts the app and returns when its window is closed.
///
/// # Panics
/// When the system cannot open a window at all.
pub fn run() {
    tauri::Builder::default()
        // First: a second copy would fight over the mouse and the stop keys.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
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
            run_action
        ])
        .run(tauri::generate_context!())
        .expect("the app could not start");
}
