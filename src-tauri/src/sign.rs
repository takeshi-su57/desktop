//! The sign everyone at the computer sees while control is on: a frame around
//! every display with a label that names the stop keys. It never takes a click
//! or the keyboard, and on Windows it is left out of captures.

use std::{
    collections::HashSet,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tauri::{
    AppHandle, LogicalSize, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, webview::PageLoadEvent,
};

/// The first web view after a system start can take this long.
const PATIENCE: Duration = Duration::from_secs(30);
/// The label alone, where no see-through frame is possible. As in sign.html.
const LABEL: LogicalSize<f64> = LogicalSize::new(480.0, 34.0);

pub trait Sign: Send + Sync {
    /// Returns once the sign is on every display, or says why it is not.
    /// Calling it again brings the sign to displays that came or changed.
    /// The sign says whether the agent or the person in the window acts.
    fn show(&self, agent: bool) -> Result<(), String>;
    fn hide(&self);
}

type Place = (PhysicalPosition<i32>, PhysicalSize<u32>);

#[derive(Default)]
struct Shown {
    windows: Vec<WebviewWindow>,
    places: Vec<Place>,
    agent: bool,
    /// Makes every window name new: an old one is free only a moment later.
    count: u64,
}

pub struct ScreenSign {
    app: AppHandle,
    shown: Mutex<Shown>,
    loaded: Arc<(Mutex<HashSet<String>>, Condvar)>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ScreenSign {
    pub fn new(app: AppHandle) -> Self {
        Self { app, shown: Mutex::default(), loaded: Arc::default() }
    }

    fn try_show(&self, shown: &mut Shown, agent: bool) -> tauri::Result<bool> {
        let frame = can_see_through(&self.app)?;
        let mut places = Vec::new();
        for monitor in self.app.available_monitors()? {
            places.push(if frame {
                (*monitor.position(), *monitor.size())
            } else {
                let size = LABEL.to_physical::<u32>(monitor.scale_factor());
                let left = monitor.size().width.saturating_sub(size.width) / 2;
                let x = monitor.position().x + i32::try_from(left).unwrap_or_default();
                (PhysicalPosition::new(x, monitor.position().y), size)
            });
        }
        let standing = shown.windows.iter().all(|window| window.is_visible().unwrap_or(false));
        if standing && !places.is_empty() && places == shown.places && agent == shown.agent {
            return Ok(true);
        }

        take_down(shown);
        for (position, size) in &places {
            shown.count += 1;
            let window = self.build(format!("sign-{}", shown.count), frame, agent)?;
            shown.windows.push(window.clone());
            // In pixels, and the place first: each display has its own scaling.
            window.set_position(*position)?;
            window.set_size(*size)?;
            window.show()?;
            window.set_ignore_cursor_events(true)?;
        }
        shown.places = places;
        shown.agent = agent;

        let (loaded, changed) = &*self.loaded;
        let waiting = |loaded: &mut HashSet<String>| {
            !shown.windows.iter().all(|window| loaded.contains(window.label()))
        };
        let (mut loaded, _) = changed
            .wait_timeout_while(lock(loaded), PATIENCE, waiting)
            .unwrap_or_else(PoisonError::into_inner);
        let complete = !waiting(&mut loaded) && !shown.windows.is_empty();
        loaded.clear();
        Ok(complete)
    }

    fn build(&self, label: String, frame: bool, agent: bool) -> tauri::Result<WebviewWindow> {
        let loaded = Arc::clone(&self.loaded);
        let page = if agent { "sign.html#agent" } else { "sign.html" };
        let window = WebviewWindowBuilder::new(&self.app, label, WebviewUrl::App(page.into()))
            .title("LuckyPlans control sign")
            .visible(false)
            .decorations(false)
            .shadow(false)
            .transparent(frame)
            .always_on_top(true)
            .visible_on_all_workspaces(true)
            .skip_taskbar(true)
            .focused(false)
            .focusable(false)
            .content_protected(!in_captures())
            .on_navigation(crate::is_our_page)
            .on_page_load(move |window, page| {
                if page.event() == PageLoadEvent::Finished {
                    lock(&loaded.0).insert(window.label().to_owned());
                    loaded.1.notify_all();
                }
            });
        crate::for_tests(window).build()
    }
}

impl Sign for ScreenSign {
    fn show(&self, agent: bool) -> Result<(), String> {
        let mut shown = lock(&self.shown);
        let result = match self.try_show(&mut shown, agent) {
            Ok(true) => return Ok(()),
            Ok(false) => Err("it did not appear".to_owned()),
            Err(err) => Err(err.to_string()),
        };
        take_down(&mut shown);
        result
    }

    fn hide(&self) {
        take_down(&mut lock(&self.shown));
    }
}

fn take_down(shown: &mut Shown) {
    shown.places.clear();
    for window in shown.windows.drain(..) {
        if let Err(err) = window.destroy() {
            eprintln!("The control sign could not be removed: {err}");
        }
    }
}

/// The end-to-end test takes a picture of the sign; nobody else can.
fn in_captures() -> bool {
    cfg!(feature = "e2e") && std::env::var_os("LUCKYPLANS_SIGN_IN_CAPTURES").is_some()
}

/// Without a compositor, Linux would paint a "see-through" window black and
/// cover the whole screen.
#[cfg(target_os = "linux")]
fn can_see_through(app: &AppHandle) -> tauri::Result<bool> {
    let (tell, told) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || {
        let _ = tell.send(gtk::gdk::Screen::default().is_some_and(|screen| screen.is_composited()));
    })?;
    Ok(told.recv_timeout(PATIENCE).unwrap_or(false))
}

#[cfg(not(target_os = "linux"))]
#[allow(clippy::unnecessary_wraps)]
fn can_see_through(_app: &AppHandle) -> tauri::Result<bool> {
    Ok(true)
}

#[cfg(test)]
mod tests {
    #[test]
    fn names_the_real_stop_keys() {
        let page = include_str!("../../sign.html");
        assert_eq!(page.matches(crate::STOP_SHORTCUT).count(), 2);
    }
}
