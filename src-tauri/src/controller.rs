//! The gate in front of the mouse and keyboard. Whoever asks (the window today,
//! an agent later) goes through `run`, and every check is made here, right
//! before the action. See SECURITY.md.

use crate::{
    actions::{Action, Direction, Keys, looks_like_secret},
    input::{InputDriver, MouseButton},
    screen::Frame,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Actions in any minute.
const MAX_PER_MINUTE: usize = 60;
/// An action must be decided on a capture no older than this.
const MAX_CAPTURE_AGE: Duration = Duration::from_secs(120);
const MAX_ACTIVITY: usize = 50;

const OFF: &str = "Computer control is off.";
const MINUTE: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Serialize)]
pub struct Activity {
    id: u64,
    /// Milliseconds since 1970, as JavaScript counts.
    at: u64,
    text: String,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlState {
    pub allowed: bool,
    /// Keys that stop control from anywhere.
    pub stop_shortcut: &'static str,
    /// Why this computer cannot be controlled, if so.
    pub unavailable: Option<String>,
    /// Newest first.
    pub activity: Vec<Activity>,
}

#[derive(Default)]
struct Memory {
    latest: Option<Frame>,
    recent: VecDeque<Instant>,
    activity: VecDeque<Activity>,
    next_id: u64,
}

type OnChange = Box<dyn Fn(&ControlState) + Send + Sync>;

pub struct Controller {
    /// Read between single keys too, so Stop also ends a long text half way.
    allowed: AtomicBool,
    /// Held for a whole action: one at a time.
    driver: Mutex<Result<Box<dyn InputDriver>, String>>,
    unavailable: Option<String>,
    stop_shortcut: &'static str,
    memory: Mutex<Memory>,
    on_change: OnChange,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Controller {
    pub fn new(
        driver: Result<Box<dyn InputDriver>, String>,
        stop_shortcut: &'static str,
        on_change: OnChange,
    ) -> Self {
        Self {
            allowed: AtomicBool::new(false),
            unavailable: driver.as_ref().err().cloned(),
            driver: Mutex::new(driver),
            stop_shortcut,
            memory: Mutex::default(),
            on_change,
        }
    }

    pub fn state(&self) -> ControlState {
        ControlState {
            allowed: self.allowed.load(Ordering::SeqCst),
            stop_shortcut: self.stop_shortcut,
            unavailable: self.unavailable.clone(),
            activity: lock(&self.memory).activity.iter().cloned().collect(),
        }
    }

    /// The person's switch. Off at every start and never saved. Never waits
    /// for a running action: that one sees the change and ends.
    pub fn set_allowed(&self, allowed: bool) -> Result<(), String> {
        if let (true, Some(reason)) = (allowed, &self.unavailable) {
            return Err(reason.clone());
        }
        if self.allowed.swap(allowed, Ordering::SeqCst) != allowed {
            self.record(if allowed { "control allowed" } else { "control stopped" }.into(), None);
        }
        Ok(())
    }

    /// The newest capture: the only one actions may be decided on.
    pub fn saw(&self, frame: Frame) {
        lock(&self.memory).latest = Some(frame);
    }

    /// Checks and performs one action. Errors are fit to show.
    pub fn run(&self, action: &Action) -> Result<(), String> {
        let result = self.perform(action);
        self.record(action.describe(), result.as_ref().err().cloned());
        result
    }

    fn check_allowed(&self) -> Result<(), String> {
        if self.allowed.load(Ordering::SeqCst) { Ok(()) } else { Err(OFF.to_owned()) }
    }

    fn perform(&self, action: &Action) -> Result<(), String> {
        self.check_allowed()?;
        let mut driver = lock(&self.driver);
        let driver = driver.as_mut().map_err(|reason| reason.clone())?;
        let frame = self.check_capture(action)?;
        let point = |x: u32, y: u32| {
            frame.to_screen(x, y).ok_or_else(|| "That point is outside the capture.".to_owned())
        };

        match action {
            Action::Type { text, .. } => {
                if looks_like_secret(text) {
                    return Err(
                        "Private keys and recovery phrases are never typed for anyone.".to_owned()
                    );
                }
                let text = text.replace("\r\n", "\n").replace('\r', "\n");
                if text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
                    return Err("That text has characters that cannot be typed.".to_owned());
                }
                self.count()?;
                for char in text.chars() {
                    self.check_allowed()?;
                    driver.type_char(char)?;
                }
                Ok(())
            }
            Action::Press { keys, .. } => {
                let keys = Keys::parse(keys)?;
                self.count()?;
                self.check_allowed()?;
                driver.press(&keys)
            }
            Action::Move { x, y, .. }
            | Action::Click { x, y, .. }
            | Action::DoubleClick { x, y, .. }
            | Action::RightClick { x, y, .. }
            | Action::Scroll { x, y, .. } => {
                let (x, y) = point(*x, *y)?;
                self.count()?;
                self.check_allowed()?;
                driver.move_to(x, y)?;
                match action {
                    Action::Click { .. } => driver.click(MouseButton::Left),
                    Action::RightClick { .. } => driver.click(MouseButton::Right),
                    Action::DoubleClick { .. } => {
                        driver.click(MouseButton::Left)?;
                        driver.click(MouseButton::Left)
                    }
                    Action::Scroll { direction, amount, .. } => {
                        let notches = i32::try_from(*amount).map_err(|err| err.to_string())?;
                        driver.scroll(if *direction == Direction::Down {
                            notches
                        } else {
                            -notches
                        })
                    }
                    _ => Ok(()),
                }
            }
        }
    }

    fn check_capture(&self, action: &Action) -> Result<Frame, String> {
        let frame = lock(&self.memory)
            .latest
            .clone()
            .filter(|frame| frame.capture_id == action.capture_id())
            .ok_or("The screen was captured again since: decide on the newest capture.")?;
        if frame.taken_at.elapsed() > MAX_CAPTURE_AGE {
            return Err("That capture is too old: capture the screen again.".to_owned());
        }
        Ok(frame)
    }

    fn count(&self) -> Result<(), String> {
        let recent = &mut lock(&self.memory).recent;
        while recent.front().is_some_and(|time| time.elapsed() >= MINUTE) {
            recent.pop_front();
        }
        if recent.len() >= MAX_PER_MINUTE {
            return Err("Too many actions in a minute: wait a moment.".to_owned());
        }
        recent.push_back(Instant::now());
        Ok(())
    }

    fn record(&self, text: String, error: Option<String>) {
        {
            let mut memory = lock(&self.memory);
            let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
            let entry = Activity {
                id: memory.next_id,
                at: u64::try_from(at).unwrap_or_default(),
                text,
                error,
            };
            memory.next_id += 1;
            memory.activity.push_front(entry);
            memory.activity.truncate(MAX_ACTIVITY);
        }
        (self.on_change)(&self.state());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::screen::Area;
    use std::sync::{Arc, mpsc};

    type Handshake = (mpsc::Sender<()>, mpsc::Receiver<()>);

    #[derive(Clone, Default)]
    struct Fake {
        done: Arc<Mutex<Vec<String>>>,
        /// Told about each typed character, and waits for an answer.
        typed: Option<Arc<Mutex<Handshake>>>,
    }

    impl Fake {
        fn log(&self, what: String) -> Result<(), String> {
            lock(&self.done).push(what);
            Ok(())
        }
    }

    impl InputDriver for Fake {
        fn move_to(&mut self, x: i32, y: i32) -> Result<(), String> {
            self.log(format!("move {x} {y}"))
        }
        fn click(&mut self, button: MouseButton) -> Result<(), String> {
            self.log(format!("click {button:?}"))
        }
        fn scroll(&mut self, notches: i32) -> Result<(), String> {
            self.log(format!("scroll {notches}"))
        }
        fn type_char(&mut self, char: char) -> Result<(), String> {
            self.log(format!("type {char}"))?;
            if let Some(typed) = &self.typed {
                let (tell, wait) = &*lock(typed);
                tell.send(()).unwrap();
                wait.recv().unwrap();
            }
            Ok(())
        }
        fn press(&mut self, keys: &Keys) -> Result<(), String> {
            self.log(format!("press {:?}", keys.key))
        }
    }

    fn controller(fake: &Fake) -> Controller {
        Controller::new(Ok(Box::new(fake.clone())), "Ctrl+Shift+F12", Box::new(|_| {}))
    }

    fn frame(id: &str) -> Frame {
        Frame {
            capture_id: id.into(),
            taken_at: Instant::now(),
            width: 100,
            height: 50,
            screen: Area { x: 1000, y: 0, width: 200, height: 100 },
        }
    }

    fn click(id: &str, x: u32) -> Action {
        Action::Click { capture_id: id.into(), x, y: 20 }
    }

    fn text(value: &str) -> Action {
        Action::Type { capture_id: "a".into(), text: value.into() }
    }

    #[test]
    fn acts_only_while_allowed() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.saw(frame("a"));
        assert_eq!(controller.run(&click("a", 10)), Err(OFF.into()));
        controller.set_allowed(true).unwrap();
        controller.run(&click("a", 10)).unwrap();
        controller.set_allowed(false).unwrap();
        assert_eq!(controller.run(&click("a", 10)), Err(OFF.into()));
        assert_eq!(*lock(&fake.done), ["move 1021 41", "click Left"]);
    }

    #[test]
    fn refuses_a_replaced_or_old_capture_and_a_point_outside() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.set_allowed(true).unwrap();
        controller.saw(frame("a"));
        controller.saw(frame("b"));
        assert!(controller.run(&click("a", 1)).unwrap_err().contains("captured again"));
        assert!(controller.run(&click("b", 100)).unwrap_err().contains("outside"));
        let mut old = frame("c");
        old.taken_at = Instant::now().checked_sub(MAX_CAPTURE_AGE + MINUTE).unwrap();
        controller.saw(old);
        assert!(controller.run(&click("c", 1)).unwrap_err().contains("too old"));
        assert!(lock(&fake.done).is_empty());
    }

    #[test]
    fn limits_actions_per_minute() {
        let controller = controller(&Fake::default());
        controller.set_allowed(true).unwrap();
        controller.saw(frame("a"));
        for _ in 0..MAX_PER_MINUTE {
            controller.run(&click("a", 1)).unwrap();
        }
        assert!(controller.run(&click("a", 1)).unwrap_err().contains("Too many"));
        lock(&controller.memory).recent[0] = Instant::now().checked_sub(MINUTE).unwrap();
        controller.run(&click("a", 1)).unwrap();
    }

    #[test]
    fn never_types_a_secret_and_never_lists_text() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.set_allowed(true).unwrap();
        controller.saw(frame("a"));
        assert!(controller.run(&text(&"ab".repeat(32))).unwrap_err().contains("never typed"));
        controller.run(&text("hello")).unwrap();
        assert_eq!(lock(&fake.done).len(), 5);
        let state = serde_json::to_string(&controller.state()).unwrap();
        assert!(!state.contains("hello") && !state.contains("abab"));
    }

    #[test]
    fn stopping_ends_a_text_half_way() {
        let (tell, told) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let fake = Fake { typed: Some(Arc::new(Mutex::new((tell, wait)))), ..Fake::default() };
        let controller = controller(&fake);
        controller.set_allowed(true).unwrap();
        controller.saw(frame("a"));
        std::thread::scope(|scope| {
            let typing = scope.spawn(|| controller.run(&text("hello")));
            told.recv().unwrap();
            controller.set_allowed(false).unwrap();
            go.send(()).unwrap();
            assert_eq!(typing.join().unwrap(), Err(OFF.into()));
        });
        assert_eq!(*lock(&fake.done), ["type h"]);
    }

    #[test]
    fn cannot_be_allowed_where_control_is_impossible() {
        let controller = Controller::new(Err("Wayland".into()), "Ctrl+Shift+F12", Box::new(|_| {}));
        assert_eq!(controller.set_allowed(true), Err("Wayland".into()));
        assert!(!controller.state().allowed);
    }
}
