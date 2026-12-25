//! The gate in front of the mouse and keyboard. Whoever asks (the person in the
//! window, or the agent) goes through `perform`, and every check is made here,
//! right before the action. See SECURITY.md.

use crate::{
    actions::{Action, Direction, Keys, Modifier, looks_like_secret},
    input::{InputDriver, MouseButton},
    screen::Frame,
    sign::Sign,
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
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
const AGENT_AT_WORK: &str = "The agent is using the computer: stop it first.";
const UPDATING: &str = "The app is being updated: control stays off until it starts again.";
const MINUTE: Duration = Duration::from_secs(60);

/// How the hands move: as a person's do, so programs see a pointer that
/// travels and buttons that stay down for a moment, and the person at the
/// computer can follow what happens. All zero in tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    /// The longest the pointer travels to a point.
    pub glide: Duration,
    /// Between two points on the way, and between wheel notches.
    pub step: Duration,
    /// How long a button stays down, and the pause before the next click.
    pub hold: Duration,
}

impl Pace {
    /// For a real mouse and keyboard.
    pub const HUMAN: Self = Self {
        glide: Duration::from_millis(160),
        step: Duration::from_millis(8),
        hold: Duration::from_millis(35),
    };
}

/// Points a drag passes at least: programs take a press and a release with
/// nothing between for a click.
const DRAG_POINTS: u32 = 6;
/// The pointer travels about this far between two points on its way.
const STRIDE: f64 = 48.0;

/// The points between `from` and `to`, without either: slow at both ends.
fn way(from: (i32, i32), to: (i32, i32), least: u32, most: u32) -> Vec<(i32, i32)> {
    let (dx, dy) = (f64::from(to.0 - from.0), f64::from(to.1 - from.1));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let wanted = (dx.hypot(dy) / STRIDE) as u32;
    let count = wanted.min(most).max(least);
    (1..=count)
        .map(|index| {
            let t = f64::from(index) / f64::from(count + 1);
            let eased = t * t * (3.0 - 2.0 * t);
            #[allow(clippy::cast_possible_truncation)]
            let at = |start: i32, length: f64| start + (length * eased).round() as i32;
            (at(from.0, dx), at(from.1, dy))
        })
        .collect()
}

/// Proof that the person gave control to the agent. It ends with the next stop:
/// control allowed again later does not bring it back.
#[derive(Clone, Copy, Debug)]
pub struct Grant(u64);

#[derive(Clone, Copy)]
enum Who {
    Person,
    Agent(Grant),
}

#[derive(Default)]
struct Switch {
    /// How often control was stopped, so a stop is never lost to a switching
    /// on that is still under way.
    stops: u64,
    /// Control, while it is on, belongs to the agent.
    agent: bool,
    /// An update is being installed: control may not come on.
    updating: bool,
}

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
    /// Whether the agent has control, and not the person in the window.
    pub agent: bool,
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
    /// Held only for a moment.
    switch: Mutex<Switch>,
    sign: Arc<dyn Sign>,
    /// Held while the sign goes up or down. Never wait for it on the window's
    /// thread, which the sign needs.
    sign_turn: Mutex<()>,
    /// Held for a whole action: one at a time.
    driver: Mutex<Result<Box<dyn InputDriver>, String>>,
    unavailable: Option<String>,
    stop_shortcut: &'static str,
    pace: Pace,
    memory: Mutex<Memory>,
    on_change: OnChange,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Controller {
    /// Without any pauses.
    #[cfg(test)]
    pub fn new(
        driver: Result<Box<dyn InputDriver>, String>,
        sign: Arc<dyn Sign>,
        stop_shortcut: &'static str,
        on_change: OnChange,
    ) -> Arc<Self> {
        Self::paced(driver, sign, stop_shortcut, Pace::default(), on_change)
    }

    pub fn paced(
        driver: Result<Box<dyn InputDriver>, String>,
        sign: Arc<dyn Sign>,
        stop_shortcut: &'static str,
        pace: Pace,
        on_change: OnChange,
    ) -> Arc<Self> {
        Arc::new(Self {
            pace,
            allowed: AtomicBool::new(false),
            switch: Mutex::default(),
            sign,
            sign_turn: Mutex::default(),
            unavailable: driver.as_ref().err().cloned(),
            driver: Mutex::new(driver),
            stop_shortcut,
            memory: Mutex::default(),
            on_change,
        })
    }

    pub fn state(&self) -> ControlState {
        let allowed = self.allowed.load(Ordering::SeqCst);
        ControlState {
            allowed,
            agent: allowed && lock(&self.switch).agent,
            stop_shortcut: self.stop_shortcut,
            unavailable: self.unavailable.clone(),
            activity: lock(&self.memory).activity.iter().cloned().collect(),
        }
    }

    /// The person's switch on. Off at every start and never saved. Control is
    /// on only once the sign is on the screen, so this takes a moment.
    pub fn allow(self: &Arc<Self>) -> Result<(), String> {
        self.switch_on(false).map(|_| ())
    }

    /// The same for the agent, with a task the person just gave it.
    pub fn allow_agent(self: &Arc<Self>) -> Result<Grant, String> {
        self.switch_on(true)
    }

    /// Whether the agent still has the control it was given.
    pub fn holds(&self, grant: Grant) -> bool {
        self.check_allowed(Who::Agent(grant)).is_ok()
    }

    /// The agent is finished. Control the person has since given is not touched.
    pub fn release(self: &Arc<Self>, grant: Grant) {
        if self.holds(grant) {
            self.stop();
        }
    }

    fn switch_on(self: &Arc<Self>, agent: bool) -> Result<Grant, String> {
        if let Some(reason) = &self.unavailable {
            return Err(reason.clone());
        }
        let stops = {
            let switch = lock(&self.switch);
            if switch.updating {
                return Err(UPDATING.to_owned());
            }
            switch.stops
        };
        let _turn = lock(&self.sign_turn);
        let state = self.state();
        if state.agent {
            return Err(AGENT_AT_WORK.to_owned());
        }
        if state.allowed && !agent {
            return Ok(Grant(stops));
        }
        self.sign.show(agent).map_err(|reason| {
            format!("Control stays off, because its sign cannot be shown: {reason}.")
        })?;
        {
            let mut now = lock(&self.switch);
            if now.stops != stops || now.updating {
                let reason = if now.updating { UPDATING } else { "Control was stopped." };
                drop(now);
                self.sign.hide();
                return Err(reason.to_owned());
            }
            now.agent = agent;
            self.allowed.store(true, Ordering::SeqCst);
        }
        let whom = if agent { "control given to the agent" } else { "control allowed" };
        self.record(whom.to_owned(), None);
        Ok(Grant(stops))
    }

    /// Keeps control off while an update installs. Refused while control is on;
    /// once given, control cannot be switched on until the hold is dropped (on
    /// Windows the app ends with the hold still held).
    pub fn hold_for_update(&self) -> Result<UpdateHold<'_>, String> {
        let mut switch = lock(&self.switch);
        // Set and read under this lock in `switch_on` too, so the two cannot cross.
        if self.allowed.load(Ordering::SeqCst) {
            return Err("Control is on: the update waits until it is off.".to_owned());
        }
        if switch.updating {
            return Err("An update is already being installed.".to_owned());
        }
        switch.updating = true;
        Ok(UpdateHold(self))
    }

    /// The switch off, at once: a running action sees the change and ends. The
    /// sign goes a moment later.
    pub fn stop(self: &Arc<Self>) {
        let was_allowed = {
            let mut switch = lock(&self.switch);
            switch.stops += 1;
            self.allowed.swap(false, Ordering::SeqCst)
        };
        if !was_allowed {
            return;
        }
        self.record("control stopped".to_owned(), None);
        let controller = Arc::clone(self);
        std::thread::spawn(move || {
            let _turn = lock(&controller.sign_turn);
            if !controller.allowed.load(Ordering::SeqCst) {
                controller.sign.hide();
            }
        });
    }

    /// While control is on, brings the sign to displays that came or changed;
    /// where that fails, control stops.
    pub fn renew_sign(self: &Arc<Self>) {
        let turn = lock(&self.sign_turn);
        let state = self.state();
        if state.allowed && self.sign.show(state.agent).is_err() {
            drop(turn);
            self.stop();
        }
    }

    /// The newest capture: the only one actions may be decided on.
    pub fn saw(&self, frame: Frame) {
        lock(&self.memory).latest = Some(frame);
    }

    /// Checks and performs one action of the person. Errors are fit to show.
    pub fn run(&self, action: &Action) -> Result<(), String> {
        let result = self.perform(Who::Person, action);
        self.record(action.describe(), result.as_ref().err().cloned());
        result
    }

    /// The same for the agent.
    pub fn run_for(&self, grant: Grant, action: &Action) -> Result<(), String> {
        let result = self.perform(Who::Agent(grant), action);
        self.record(format!("agent: {}", action.describe()), result.as_ref().err().cloned());
        result
    }

    fn check_allowed(&self, who: Who) -> Result<(), String> {
        if !self.allowed.load(Ordering::SeqCst) {
            return Err(OFF.to_owned());
        }
        let switch = lock(&self.switch);
        match who {
            Who::Person if switch.agent => Err(AGENT_AT_WORK.to_owned()),
            Who::Agent(Grant(stops)) if !switch.agent || switch.stops != stops => {
                Err(OFF.to_owned())
            }
            _ => Ok(()),
        }
    }

    fn perform(&self, who: Who, action: &Action) -> Result<(), String> {
        self.check_allowed(who)?;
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
                    self.check_allowed(who)?;
                    driver.type_char(char)?;
                }
                Ok(())
            }
            Action::Press { keys, times, .. } => {
                let keys = Keys::parse(keys)?;
                self.count()?;
                for time in 0..times.unwrap_or(1) {
                    if time > 0 {
                        std::thread::sleep(self.pace.hold);
                    }
                    self.check_allowed(who)?;
                    driver.press(&keys)?;
                }
                Ok(())
            }
            Action::Move { x, y, .. }
            | Action::Click { x, y, .. }
            | Action::DoubleClick { x, y, .. }
            | Action::TripleClick { x, y, .. }
            | Action::RightClick { x, y, .. }
            | Action::MiddleClick { x, y, .. }
            | Action::Drag { x, y, .. }
            | Action::Scroll { x, y, .. } => {
                let from = point(*x, *y)?;
                // Everything is checked before anything moves.
                let to = match action {
                    Action::Drag { to_x, to_y, .. } => Some(point(*to_x, *to_y)?),
                    _ => None,
                };
                let held = match action {
                    Action::Click { hold: Some(hold), .. } => Modifier::parse_all(hold)?,
                    _ => vec![],
                };
                self.count()?;
                self.check_allowed(who)?;
                self.glide(who, driver.as_mut(), from)?;
                match action {
                    Action::Click { .. } => {
                        self.click(who, driver.as_mut(), MouseButton::Left, 1, &held)
                    }
                    Action::DoubleClick { .. } => {
                        self.click(who, driver.as_mut(), MouseButton::Left, 2, &held)
                    }
                    Action::TripleClick { .. } => {
                        self.click(who, driver.as_mut(), MouseButton::Left, 3, &held)
                    }
                    Action::RightClick { .. } => {
                        self.click(who, driver.as_mut(), MouseButton::Right, 1, &held)
                    }
                    Action::MiddleClick { .. } => {
                        self.click(who, driver.as_mut(), MouseButton::Middle, 1, &held)
                    }
                    Action::Scroll { direction, amount, .. } => {
                        let notch = match direction {
                            Direction::Down | Direction::Right => 1,
                            Direction::Up | Direction::Left => -1,
                        };
                        let sideways = matches!(direction, Direction::Left | Direction::Right);
                        // Notch by notch, as a wheel turns: a stop ends it half way.
                        for turned in 0..*amount {
                            if turned > 0 {
                                std::thread::sleep(self.pace.step);
                            }
                            self.check_allowed(who)?;
                            driver.scroll(notch, sideways)?;
                        }
                        Ok(())
                    }
                    _ => match to {
                        Some(to) => self.drag(who, driver.as_mut(), from, to),
                        None => Ok(()),
                    },
                }
            }
        }
    }

    /// Brings the pointer to a point along a way, as a hand does, and fails
    /// when it did not arrive. A stop ends it on the way.
    fn glide(&self, who: Who, driver: &mut dyn InputDriver, to: (i32, i32)) -> Result<(), String> {
        let most = u32::try_from(self.pace.glide.as_millis() / self.pace.step.as_millis().max(1))
            .unwrap_or(0);
        // Not knowing where the pointer is only costs the way there.
        if let (true, Ok(from)) = (most > 0, driver.location()) {
            for (x, y) in way(from, to, 0, most) {
                self.check_allowed(who)?;
                driver.pass_by(x, y)?;
                std::thread::sleep(self.pace.step);
            }
        }
        self.check_allowed(who)?;
        driver.move_to(to.0, to.1)
    }

    /// Clicks where the pointer is, with modifiers held. What went down is
    /// always let go: a stuck button or Ctrl would change everything the
    /// person does next.
    fn click(
        &self,
        who: Who,
        driver: &mut dyn InputDriver,
        button: MouseButton,
        times: u32,
        held: &[Modifier],
    ) -> Result<(), String> {
        let mut result = Ok(());
        let mut down = Vec::new();
        for modifier in held {
            if result.is_ok() {
                down.push(*modifier);
                result = driver.modifier(*modifier, true);
            }
        }
        for time in 0..times {
            if result.is_err() {
                break;
            }
            if time > 0 {
                std::thread::sleep(self.pace.hold);
            }
            result = self.check_allowed(who).and_then(|()| {
                let pressed = driver.button(button, true);
                std::thread::sleep(self.pace.hold);
                pressed.and(driver.button(button, false))
            });
        }
        for modifier in down.into_iter().rev() {
            result = result.and(driver.modifier(modifier, false));
        }
        result
    }

    /// With the pointer at `from`: presses, travels to `to`, and lets go,
    /// also when it is stopped on the way.
    fn drag(
        &self,
        who: Who,
        driver: &mut dyn InputDriver,
        from: (i32, i32),
        to: (i32, i32),
    ) -> Result<(), String> {
        let most = u32::try_from(self.pace.glide.as_millis() / self.pace.step.as_millis().max(1))
            .unwrap_or(0);
        self.check_allowed(who)?;
        let pressed = driver.button(MouseButton::Left, true);
        let carried = pressed.and_then(|()| {
            // Programs begin a drag only once the pointer leaves with the button down.
            std::thread::sleep(self.pace.hold);
            for (x, y) in way(from, to, DRAG_POINTS, (most * 2).max(DRAG_POINTS)) {
                self.check_allowed(who)?;
                driver.pass_by(x, y)?;
                std::thread::sleep(self.pace.step);
            }
            self.check_allowed(who)?;
            driver.move_to(to.0, to.1)?;
            // And drop only where the pointer has been seen to rest.
            std::thread::sleep(self.pace.hold);
            Ok(())
        });
        carried.and(driver.button(MouseButton::Left, false))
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

/// See `Controller::hold_for_update`.
pub struct UpdateHold<'a>(&'a Controller);

impl Drop for UpdateHold<'_> {
    fn drop(&mut self) {
        lock(&self.0.switch).updating = false;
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
        /// Told about each typed character and each point passed, and waits for an answer.
        typed: Option<Arc<Mutex<Handshake>>>,
    }

    impl Fake {
        fn log(&self, what: String) -> Result<(), String> {
            lock(&self.done).push(what);
            Ok(())
        }
    }

    impl InputDriver for Fake {
        fn location(&mut self) -> Result<(i32, i32), String> {
            Ok((0, 0))
        }
        fn move_to(&mut self, x: i32, y: i32) -> Result<(), String> {
            self.log(format!("move {x} {y}"))
        }
        fn pass_by(&mut self, x: i32, y: i32) -> Result<(), String> {
            self.log(format!("pass {x} {y}"))?;
            if let Some(passed) = &self.typed {
                let (tell, wait) = &*lock(passed);
                tell.send(()).unwrap();
                wait.recv().unwrap();
            }
            Ok(())
        }
        fn button(&mut self, button: MouseButton, down: bool) -> Result<(), String> {
            self.log(format!("{button:?} {}", if down { "down" } else { "up" }))
        }
        fn scroll(&mut self, notches: i32, sideways: bool) -> Result<(), String> {
            self.log(format!("scroll {notches}{}", if sideways { " sideways" } else { "" }))
        }
        fn modifier(&mut self, modifier: Modifier, down: bool) -> Result<(), String> {
            self.log(format!("{modifier:?} {}", if down { "down" } else { "up" }))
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

    /// Keeps whether it is up, and can be made to fail or to take its time.
    #[derive(Default)]
    struct FakeSign {
        up: AtomicBool,
        fails: AtomicBool,
        slow: Option<Mutex<Handshake>>,
    }

    impl Sign for FakeSign {
        fn show(&self, _agent: bool) -> Result<(), String> {
            if let Some(slow) = &self.slow {
                let (tell, wait) = &*lock(slow);
                tell.send(()).unwrap();
                wait.recv().unwrap();
            }
            if self.fails.load(Ordering::SeqCst) {
                return Err("no screen".into());
            }
            self.up.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn hide(&self) {
            self.up.store(false, Ordering::SeqCst);
        }
    }

    fn with_sign(fake: &Fake, sign: &Arc<FakeSign>) -> Arc<Controller> {
        let sign: Arc<dyn Sign> = sign.clone();
        Controller::new(Ok(Box::new(fake.clone())), sign, "Ctrl+Shift+F12", Box::new(|_| {}))
    }

    fn controller(fake: &Fake) -> Arc<Controller> {
        with_sign(fake, &Arc::default())
    }

    fn frame(id: &str) -> Frame {
        Frame {
            capture_id: id.into(),
            taken_at: Instant::now(),
            width: 100,
            height: 50,
            screen: Area { x: 1000, y: 0, width: 200, height: 100 },
            part: None,
            picture: Arc::default(),
        }
    }

    fn click(id: &str, x: u32) -> Action {
        Action::Click { capture_id: id.into(), x, y: 20, hold: None }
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
        controller.allow().unwrap();
        controller.run(&click("a", 10)).unwrap();
        controller.stop();
        assert_eq!(controller.run(&click("a", 10)), Err(OFF.into()));
        assert_eq!(*lock(&fake.done), ["move 1021 41", "Left down", "Left up"]);
    }

    #[test]
    fn clicks_drags_and_scrolls_as_a_hand_does() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.allow().unwrap();
        controller.saw(frame("a"));
        let done = |action: Action| {
            lock(&fake.done).clear();
            controller.run(&action).unwrap();
            lock(&fake.done).join(", ")
        };
        let id = || "a".to_owned();

        let held =
            Action::Click { capture_id: id(), x: 10, y: 20, hold: Some("ctrl+shift".into()) };
        assert_eq!(
            done(held),
            "move 1021 41, Ctrl down, Shift down, Left down, Left up, Shift up, Ctrl up"
        );
        assert_eq!(
            done(Action::TripleClick { capture_id: id(), x: 10, y: 20 }),
            "move 1021 41, Left down, Left up, Left down, Left up, Left down, Left up"
        );
        assert_eq!(
            done(Action::MiddleClick { capture_id: id(), x: 10, y: 20 }),
            "move 1021 41, Middle down, Middle up"
        );
        let scroll = Action::Scroll {
            capture_id: id(),
            x: 10,
            y: 20,
            direction: Direction::Left,
            amount: 2,
        };
        assert_eq!(done(scroll), "move 1021 41, scroll -1 sideways, scroll -1 sideways");
        let press = Action::Press { capture_id: id(), keys: "tab".into(), times: Some(3) };
        assert_eq!(done(press), "press Tab, press Tab, press Tab");

        // The button goes down at the start, passes points on the way, and comes up at the end.
        let drag = done(Action::Drag { capture_id: id(), x: 10, y: 20, to_x: 60, to_y: 20 });
        let steps: Vec<&str> = drag.split(", ").collect();
        assert_eq!(steps[..2], ["move 1021 41", "Left down"]);
        assert_eq!(steps[steps.len() - 2..], ["move 1121 41", "Left up"]);
        let passed = &steps[2..steps.len() - 2];
        assert!(passed.len() >= 6 && passed.iter().all(|step| step.starts_with("pass ")), "{drag}");

        // A drag that ends outside the capture never begins.
        lock(&fake.done).clear();
        let outside = Action::Drag { capture_id: id(), x: 10, y: 20, to_x: 100, to_y: 20 };
        assert!(controller.run(&outside).unwrap_err().contains("outside"));
        assert!(lock(&fake.done).is_empty());
    }

    #[test]
    fn a_stop_in_the_middle_of_a_drag_lets_the_button_go() {
        let (tell, told) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let fake = Fake { typed: Some(Arc::new(Mutex::new((tell, wait)))), ..Fake::default() };
        let controller = controller(&fake);
        controller.allow().unwrap();
        controller.saw(frame("a"));
        let drag = Action::Drag { capture_id: "a".into(), x: 10, y: 20, to_x: 60, to_y: 20 };
        std::thread::scope(|scope| {
            let dragging = scope.spawn(|| controller.run(&drag));
            told.recv().unwrap();
            controller.stop();
            go.send(()).unwrap();
            assert_eq!(dragging.join().unwrap(), Err(OFF.into()));
        });
        let done = lock(&fake.done);
        assert_eq!(done.len(), 4, "{done:?}");
        assert_eq!(done[1], "Left down");
        assert_eq!(done[3], "Left up");
    }

    #[test]
    fn the_pointer_travels_to_its_point() {
        let fake = Fake::default();
        let sign: Arc<dyn Sign> = Arc::new(FakeSign::default());
        let pace = Pace {
            glide: Duration::from_millis(10),
            step: Duration::from_millis(1),
            hold: Duration::ZERO,
        };
        let controller = Controller::paced(
            Ok(Box::new(fake.clone())),
            sign,
            "Ctrl+Shift+F12",
            pace,
            Box::new(|_| {}),
        );
        controller.allow().unwrap();
        controller.saw(frame("a"));
        // From 0, 0 (where the fake pointer is) to 1021, 41.
        controller.run(&click("a", 10)).unwrap();
        let done = lock(&fake.done);
        let passed: Vec<i32> = done
            .iter()
            .filter_map(|step| step.strip_prefix("pass "))
            .map(|point| point.split(' ').next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(passed.len(), 10, "{done:?}");
        assert!(passed.windows(2).all(|pair| pair[0] < pair[1]) && passed[9] < 1021);
        assert_eq!(done[10..], ["move 1021 41", "Left down", "Left up"]);

        assert!(way((0, 0), (10, 10), 0, 20).is_empty());
        assert_eq!(way((0, 0), (100, 0), 3, 20), [(16, 0), (50, 0), (84, 0)]);
        assert_eq!(way((5, 5), (-4795, 5), 0, 4).len(), 4);
    }

    #[test]
    fn refuses_a_replaced_or_old_capture_and_a_point_outside() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.allow().unwrap();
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
        controller.allow().unwrap();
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
        controller.allow().unwrap();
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
        controller.allow().unwrap();
        controller.saw(frame("a"));
        std::thread::scope(|scope| {
            let typing = scope.spawn(|| controller.run(&text("hello")));
            told.recv().unwrap();
            controller.stop();
            go.send(()).unwrap();
            assert_eq!(typing.join().unwrap(), Err(OFF.into()));
        });
        assert_eq!(*lock(&fake.done), ["type h"]);
    }

    #[test]
    fn a_stop_ends_the_agents_control_for_good() {
        let fake = Fake::default();
        let controller = controller(&fake);
        controller.saw(frame("a"));
        controller.allow().unwrap();
        // The agent takes over from the person, who then only can stop it.
        let grant = controller.allow_agent().unwrap();
        assert_eq!(controller.run(&click("a", 10)), Err(AGENT_AT_WORK.into()));
        assert_eq!(controller.allow(), Err(AGENT_AT_WORK.into()));
        controller.run_for(grant, &click("a", 10)).unwrap();

        controller.stop();
        controller.allow().unwrap();
        assert!(!controller.holds(grant));
        assert_eq!(controller.run_for(grant, &click("a", 10)), Err(OFF.into()));
        // The agent ending late leaves the person's control alone.
        controller.release(grant);
        assert!(controller.state().allowed);
        assert_eq!(*lock(&fake.done), ["move 1021 41", "Left down", "Left up"]);
    }

    #[test]
    fn cannot_be_allowed_where_control_is_impossible() {
        let controller = Controller::new(
            Err("Wayland".into()),
            Arc::new(FakeSign::default()),
            "Ctrl+Shift+F12",
            Box::new(|_| {}),
        );
        assert_eq!(controller.allow(), Err("Wayland".into()));
        assert!(!controller.state().allowed);
    }
    #[test]
    fn the_sign_is_up_exactly_while_control_is_on() {
        let sign = Arc::new(FakeSign::default());
        let up = || sign.up.load(Ordering::SeqCst);
        let controller = with_sign(&Fake::default(), &sign);
        controller.allow().unwrap();
        assert!(up());
        controller.stop();
        for _ in 0..200 {
            if !up() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!up());

        sign.fails.store(true, Ordering::SeqCst);
        assert!(controller.allow().unwrap_err().contains("sign cannot be shown"));
        assert!(!controller.state().allowed);
    }

    #[test]
    fn control_stops_when_the_sign_is_lost() {
        let sign = Arc::new(FakeSign::default());
        let controller = with_sign(&Fake::default(), &sign);
        controller.allow().unwrap();
        controller.renew_sign();
        assert!(controller.state().allowed);
        sign.fails.store(true, Ordering::SeqCst);
        controller.renew_sign();
        assert!(!controller.state().allowed);
    }

    #[test]
    fn an_update_waits_for_control_to_be_off_and_keeps_it_off() {
        let controller = controller(&Fake::default());
        controller.allow().unwrap();
        assert!(controller.hold_for_update().is_err());
        controller.stop();
        let hold = controller.hold_for_update().unwrap();
        assert_eq!(controller.allow(), Err(UPDATING.into()));
        assert_eq!(controller.allow_agent().unwrap_err(), UPDATING);
        assert!(controller.hold_for_update().is_err());
        drop(hold);
        controller.allow().unwrap();
    }

    #[test]
    fn an_update_that_begins_while_the_sign_goes_up_keeps_control_off() {
        let (tell, told) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let sign =
            Arc::new(FakeSign { slow: Some(Mutex::new((tell, wait))), ..FakeSign::default() });
        let controller = with_sign(&Fake::default(), &sign);
        std::thread::scope(|scope| {
            let allowing = scope.spawn(|| controller.allow());
            told.recv().unwrap();
            let hold = controller.hold_for_update().unwrap();
            go.send(()).unwrap();
            assert_eq!(allowing.join().unwrap(), Err(UPDATING.into()));
            drop(hold);
        });
        assert!(!controller.state().allowed && !sign.up.load(Ordering::SeqCst));
    }

    #[test]
    fn a_stop_while_the_sign_goes_up_wins() {
        let (tell, told) = mpsc::channel();
        let (go, wait) = mpsc::channel();
        let sign =
            Arc::new(FakeSign { slow: Some(Mutex::new((tell, wait))), ..FakeSign::default() });
        let controller = with_sign(&Fake::default(), &sign);
        std::thread::scope(|scope| {
            let allowing = scope.spawn(|| controller.allow());
            told.recv().unwrap();
            controller.stop();
            go.send(()).unwrap();
            assert_eq!(allowing.join().unwrap(), Err("Control was stopped.".into()));
        });
        assert!(!controller.state().allowed && !sign.up.load(Ordering::SeqCst));
    }
}
