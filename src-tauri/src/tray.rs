//! The icon in the notification area (the system tray): the app lives there
//! when its window is closed. Its menu opens the window, stops control and
//! quits. Closing the window stops control first: the app never acts while it
//! sits in the tray. See SECURITY.md.

use crate::controller::ControlState;
use tauri::{
    AppHandle, Wry,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

const OPEN: &str = "open";
const STOP: &str = "stop";
const QUIT: &str = "quit";

/// What the tray asks of the app.
pub struct Handlers {
    pub open: fn(&AppHandle),
    pub stop: fn(&AppHandle),
    pub quit: fn(&AppHandle),
}

pub struct Tray {
    icon: TrayIcon,
    stop: MenuItem<Wry>,
}

/// The tooltip for this state of control, and whether the screen is shared
/// with the device room.
pub fn tooltip(state: &ControlState, shared: bool) -> String {
    let doing = match (state.allowed, state.agent) {
        (true, true) => " · the agent is at work",
        (true, false) => " · control is on",
        _ => "",
    };
    let shared = if shared { " · the screen is shared with the room" } else { "" };
    format!("LuckyPlans{doing}{shared}")
}

impl Tray {
    pub fn build(app: &AppHandle, stop_shortcut: &str, handlers: Handlers) -> tauri::Result<Self> {
        let open = MenuItem::with_id(app, OPEN, "Open LuckyPlans", true, None::<&str>)?;
        let stop = MenuItem::with_id(
            app,
            STOP,
            format!("Stop control ({stop_shortcut})"),
            false,
            None::<&str>,
        )?;
        let quit = MenuItem::with_id(app, QUIT, "Quit LuckyPlans", true, None::<&str>)?;
        let separator = PredefinedMenuItem::separator(app)?;
        let menu = Menu::with_items(app, &[&open, &stop, &separator, &quit])?;

        let mut builder = TrayIconBuilder::with_id("main")
            .tooltip("LuckyPlans")
            .menu(&menu)
            // A left click opens the window, as in other tray apps; the menu is on the right.
            .show_menu_on_left_click(false)
            .on_menu_event(move |app: &AppHandle, event: MenuEvent| match event.id().as_ref() {
                OPEN => (handlers.open)(app),
                STOP => (handlers.stop)(app),
                QUIT => (handlers.quit)(app),
                _ => {}
            })
            .on_tray_icon_event(move |tray: &TrayIcon, event: TrayIconEvent| {
                let left_up = matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
                );
                if left_up {
                    (handlers.open)(tray.app_handle());
                }
            });
        if let Some(icon) = app.default_window_icon() {
            builder = builder.icon(icon.clone());
        }
        Ok(Self { icon: builder.build(app)?, stop })
    }

    /// Shows the state of control and of sharing. Never waits for the window's thread.
    pub fn show(&self, state: &ControlState, shared: bool) {
        let (icon, stop) = (self.icon.clone(), self.stop.clone());
        let (text, allowed) = (tooltip(state, shared), state.allowed);
        let _ = self.icon.app_handle().run_on_main_thread(move || {
            let _ = icon.set_tooltip(Some(text));
            let _ = stop.set_enabled(allowed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(allowed: bool, agent: bool) -> ControlState {
        ControlState {
            allowed,
            agent,
            stop_shortcut: "Ctrl+Shift+F12",
            unavailable: None,
            activity: vec![],
        }
    }

    #[test]
    fn says_when_control_is_on() {
        assert_eq!(tooltip(&state(false, false), false), "LuckyPlans");
        assert_eq!(tooltip(&state(true, false), false), "LuckyPlans · control is on");
        assert_eq!(tooltip(&state(true, true), false), "LuckyPlans · the agent is at work");
        assert_eq!(
            tooltip(&state(true, true), true),
            "LuckyPlans · the agent is at work · the screen is shared with the room"
        );
    }
}
