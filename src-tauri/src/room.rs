//! The device room: admins of the LuckyPlans server see this computer's screen
//! and the agent's work in the web app, and may give the agent a task (design:
//! `docs/device-room.md` in the server's repository; rules: SECURITY.md).
//!
//! The person at the computer decides, with two switches that are off at every
//! start and turned on only in our window: **Share with the room**, then
//! **Take tasks from the room**. Any stop turns tasks off again. A task from
//! the room starts the same agent as a task typed here, with its limits and
//! the controller's checks; the room never moves the mouse or types itself.

use crate::{
    account::Account,
    agent::{Agent, Order, Outcome},
    api::{self, Command, RoomRefusal},
    controller::Controller,
    screen::{self, Preview},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::{VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Between two publishes, unless something changed.
pub const EVERY: Duration = Duration::from_secs(5);
/// Tasks and answers from the room in any hour.
const MAX_PER_HOUR: usize = 10;
const HOUR: Duration = Duration::from_secs(60 * 60);
/// A command asked longer ago than this is not carried out.
const MAX_AGE_MS: u64 = 60_000;
/// Command ids kept, so a command that arrives twice runs once.
const REMEMBERED: usize = 200;
const MAX_LOG: usize = 30;

pub const SHARE_FIRST: &str = "Share with the room first.";
const TASKS_OFF: &str = "Tasks from the room are off on this computer.";

/// The agent, as the room sees it: the real one, or a fake one in tests.
pub trait Worker: Send + Sync {
    fn running(&self) -> bool;
    /// The last run ended with a question for the person.
    fn asking(&self) -> bool;
    fn start(&self, order: &Order) -> Result<(), String>;
    /// What the room is told about the agent.
    fn report(&self) -> Value;
}

/// The server, or a fake one in tests.
pub trait Server: Send + Sync {
    fn publish(&self, share: &Value) -> Result<Vec<Command>, RoomRefusal>;
    fn report(&self, id: &str, ok: bool, message: &str);
}

/// What the room sees of the screen.
pub trait Eyes: Send + Sync {
    fn preview(&self, display_id: u32) -> Result<Preview, String>;
}

/// The room, as the window shows it.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomState {
    pub device_id: String,
    pub label: String,
    pub sharing: bool,
    pub tasks: bool,
    pub display_id: Option<u32>,
    /// When the server last took the share, in milliseconds since 1970.
    pub published_at: Option<u64>,
    /// Why sharing does not work right now, or why it stopped.
    pub problem: Option<String>,
    /// What the room asked, newest first.
    pub log: Vec<RoomEvent>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomEvent {
    pub at: u64,
    pub text: String,
    pub error: Option<String>,
}

#[derive(Default)]
struct Memory {
    state: RoomState,
    /// Goes up whenever sharing starts or stops: an older publisher ends.
    turn: u64,
    /// Command ids already taken.
    seen: VecDeque<String>,
    /// When tasks and answers from the room were started.
    started: VecDeque<Instant>,
    /// The picture the server has, so an unchanged screen is not sent again.
    sent_picture: Option<u64>,
}

type OnChange = Box<dyn Fn(&RoomState) + Send + Sync>;

pub struct Room {
    memory: Mutex<Memory>,
    /// Wakes the publisher early: something changed.
    poke: (Mutex<bool>, Condvar),
    /// Held for each publish, so they reach the server one after another and
    /// the word that sharing stopped is never overtaken by an older picture.
    sending: Mutex<()>,
    version: String,
    controller: Arc<Controller>,
    worker: Box<dyn Worker>,
    server: Box<dyn Server>,
    eyes: Box<dyn Eyes>,
    every: Duration,
    on_change: OnChange,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Everything a room needs that comes from the rest of the app.
pub struct Parts {
    pub device: (String, String),
    pub version: String,
    pub controller: Arc<Controller>,
    pub worker: Box<dyn Worker>,
    pub server: Box<dyn Server>,
    pub eyes: Box<dyn Eyes>,
    pub every: Duration,
    pub on_change: OnChange,
}

impl Room {
    pub fn new(parts: Parts) -> Arc<Self> {
        let (device_id, label) = parts.device;
        let state = RoomState { device_id, label, ..RoomState::default() };
        Arc::new(Self {
            memory: Mutex::new(Memory { state, ..Memory::default() }),
            poke: (Mutex::new(false), Condvar::new()),
            sending: Mutex::new(()),
            version: parts.version,
            controller: parts.controller,
            worker: parts.worker,
            server: parts.server,
            eyes: parts.eyes,
            every: parts.every,
            on_change: parts.on_change,
        })
    }

    pub fn state(&self) -> RoomState {
        lock(&self.memory).state.clone()
    }

    fn change(&self, work: impl FnOnce(&mut Memory)) {
        let state = {
            let mut memory = lock(&self.memory);
            work(&mut memory);
            memory.state.clone()
        };
        (self.on_change)(&state);
        self.wake();
    }

    /// Publishes soon: the agent or a switch changed.
    pub fn wake(&self) {
        *lock(&self.poke.0) = true;
        self.poke.1.notify_all();
    }

    /// The person's switch, or another display while sharing. Only from our window.
    pub fn share(self: &Arc<Self>, display_id: u32) {
        let start = {
            let mut memory = lock(&self.memory);
            memory.state.display_id = Some(display_id);
            memory.state.problem = None;
            memory.sent_picture = None;
            if memory.state.sharing {
                None
            } else {
                memory.state.sharing = true;
                memory.turn += 1;
                Some(memory.turn)
            }
        };
        self.change(|_| {});
        if let Some(turn) = start {
            let room = Arc::clone(self);
            thread::spawn(move || room.publish_while(turn));
        }
    }

    /// Sharing off, and with it tasks. The room is told at once.
    pub fn unshare(self: &Arc<Self>) {
        self.end_sharing(None);
    }

    fn end_sharing(self: &Arc<Self>, problem: Option<&str>) {
        let (was_sharing, turn) = {
            let mut memory = lock(&self.memory);
            let was = memory.state.sharing;
            memory.state.sharing = false;
            memory.state.tasks = false;
            if problem.is_some() {
                memory.state.problem = problem.map(str::to_owned);
            }
            memory.turn += 1;
            memory.sent_picture = None;
            (was, memory.turn)
        };
        self.change(|_| {});
        if was_sharing && problem.is_none() {
            // The server drops the picture it has as soon as it hears this.
            let room = Arc::clone(self);
            thread::spawn(move || {
                let _ = room.publish_in(turn, &room.share_input(false, None, None));
            });
        }
    }

    /// The person's second switch. Only from our window.
    pub fn allow_tasks(&self, on: bool) -> Result<(), String> {
        if on && !self.state().sharing {
            return Err(SHARE_FIRST.to_owned());
        }
        self.change(|memory| memory.state.tasks = on);
        Ok(())
    }

    /// Any stop: a run ends, and the room may not start another one until the
    /// person turns tasks on again.
    pub fn tasks_off(&self) {
        if self.state().tasks {
            self.change(|memory| memory.state.tasks = false);
        }
    }

    pub fn set_label(&self, label: String) {
        self.change(|memory| memory.state.label = label);
    }

    /// Publishes while `turn` is still the latest: after sharing starts or
    /// stops, an older publish is dropped, and one already on its way is
    /// finished before the next one starts.
    fn publish_in(&self, turn: u64, share: &Value) -> Option<Result<Vec<Command>, RoomRefusal>> {
        let _sending = lock(&self.sending);
        if lock(&self.memory).turn != turn {
            return None;
        }
        Some(self.server.publish(share))
    }

    fn publish_while(self: Arc<Self>, turn: u64) {
        let current = || lock(&self.memory).turn == turn;
        while current() {
            let (display, picture) = self.look();
            let image = picture.as_ref().map(|(image, _)| image.clone());
            let share = self.share_input(true, display.as_ref(), image);
            let Some(published) = self.publish_in(turn, &share) else { return };
            match published {
                Ok(commands) => {
                    self.change(|memory| {
                        memory.state.published_at = Some(now_ms());
                        memory.state.problem = None;
                        if let Some((_, hash)) = picture {
                            memory.sent_picture = Some(hash);
                        }
                    });
                    for command in commands {
                        self.take(command);
                    }
                }
                Err(RoomRefusal::Unsupported) => {
                    return self.end_sharing(Some(
                        "This LuckyPlans server does not have the device room yet.",
                    ));
                }
                Err(RoomRefusal::SignedOut) => {
                    return self.end_sharing(Some("Sign in again to share with the room."));
                }
                Err(RoomRefusal::Other(reason)) => {
                    self.change(|memory| memory.state.problem = Some(reason));
                }
            }
            let (poked, wakes) = &self.poke;
            let mut poked = lock(poked);
            let until = Instant::now() + self.every;
            while !*poked && current() {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                poked = wakes.wait_timeout(poked, left).unwrap_or_else(PoisonError::into_inner).0;
            }
            *poked = false;
        }
    }

    /// The shared display now, unless the server already has this picture.
    fn look(&self) -> (Option<Preview>, Option<(String, u64)>) {
        let (display_id, sent) = {
            let memory = lock(&self.memory);
            (memory.state.display_id, memory.sent_picture)
        };
        let Some(display_id) = display_id else { return (None, None) };
        match self.eyes.preview(display_id) {
            Ok(preview) => {
                let mut hasher = DefaultHasher::new();
                preview.image.hash(&mut hasher);
                let hash = hasher.finish();
                let image = (sent != Some(hash)).then(|| preview.image.clone());
                (Some(preview), image.map(|image| (image, hash)))
            }
            Err(reason) => {
                self.change(|memory| memory.state.problem = Some(reason));
                (None, None)
            }
        }
    }

    /// `capture` is left out (null) when the server already has the picture.
    fn share_input(
        &self,
        sharing: bool,
        display: Option<&Preview>,
        capture: Option<String>,
    ) -> Value {
        let state = self.state();
        let display = display.map_or(
            Value::Null,
            |preview| json!({ "width": preview.width, "height": preview.height }),
        );
        json!({
            "deviceId": state.device_id,
            "label": state.label,
            "appVersion": self.version,
            "sharing": sharing,
            "controlAllowed": sharing && state.tasks,
            "display": display,
            "agent": self.worker.report(),
            "capture": capture.map_or(Value::Null, Value::from),
        })
    }

    /// A command from the room, pushed on the link or returned by a publish.
    /// Each one runs once, and the room hears what came of it.
    pub fn take(&self, command: Command) {
        {
            let mut memory = lock(&self.memory);
            if memory.seen.contains(&command.id) {
                return;
            }
            if memory.seen.len() >= REMEMBERED {
                memory.seen.pop_front();
            }
            memory.seen.push_back(command.id.clone());
        }
        let result = self.carry_out(&command);
        let by = command.by.as_deref().unwrap_or("An admin");
        let text = match command.kind.as_str() {
            "task" => format!("{by} gave a task: {}", command.text.as_deref().unwrap_or_default()),
            "answer" => format!("{by} answered: {}", command.text.as_deref().unwrap_or_default()),
            "stop" => format!("{by} stopped the agent"),
            "pause" => format!("{by} turned sharing off"),
            other => format!("{by} asked for something unknown ({other})"),
        };
        let (ok, message) = match &result {
            Ok(message) => (true, message.clone()),
            Err(reason) => (false, reason.clone()),
        };
        self.change(|memory| {
            let event = RoomEvent { at: now_ms(), text, error: result.err() };
            memory.state.log.insert(0, event);
            memory.state.log.truncate(MAX_LOG);
        });
        self.server.report(&command.id, ok, &message);
    }

    fn carry_out(&self, command: &Command) -> Result<String, String> {
        let late = command.age_ms > MAX_AGE_MS;
        if late && command.kind != "stop" {
            return Err("It came more than a minute late, so it was not done.".to_owned());
        }
        match command.kind.as_str() {
            // Never refused: a stop is the room's to give, at any time.
            "stop" => {
                self.controller.stop();
                self.tasks_off();
                Ok("Stopped. Tasks from the room are off until the person turns them on.".into())
            }
            "pause" => {
                // Sharing ends from here on; the next publish says so.
                let mut turn = 0;
                self.change(|memory| {
                    memory.state.sharing = false;
                    memory.state.tasks = false;
                    memory.turn += 1;
                    memory.sent_picture = None;
                    turn = memory.turn;
                });
                let _ = self.publish_in(turn, &self.share_input(false, None, None));
                Ok("Sharing is off.".into())
            }
            kind @ ("task" | "answer") => self.start(kind == "answer", command),
            _ => Err("This app does not know that command.".into()),
        }
    }

    fn start(&self, answer: bool, command: &Command) -> Result<String, String> {
        let state = self.state();
        if !state.sharing {
            return Err("This computer does not share with the room.".to_owned());
        }
        if !state.tasks {
            return Err(TASKS_OFF.to_owned());
        }
        let display_id = state.display_id.ok_or(SHARE_FIRST)?;
        if self.worker.running() {
            return Err("The agent is already at work.".to_owned());
        }
        if answer && !self.worker.asking() {
            return Err("The agent has no question to answer.".to_owned());
        }
        {
            let mut memory = lock(&self.memory);
            let hour_ago = Instant::now().checked_sub(HOUR);
            memory.started.retain(|at| hour_ago.is_none_or(|ago| *at > ago));
            if memory.started.len() >= MAX_PER_HOUR {
                return Err(format!("At most {MAX_PER_HOUR} tasks and answers an hour."));
            }
            memory.started.push_back(Instant::now());
        }
        let order = Order {
            text: command.text.clone().unwrap_or_default(),
            display_id,
            // Turning sharing on is the person's consent to captures leaving the computer.
            share_captures: true,
            follow_up: answer,
            from: Some(command.by.clone().unwrap_or_else(|| "an admin".to_owned())),
        };
        self.worker.start(&order)?;
        Ok("The agent is at work.".to_owned())
    }
}

/// The real agent.
impl Worker for Arc<Agent> {
    fn running(&self) -> bool {
        Agent::running(self)
    }

    fn asking(&self) -> bool {
        let state = self.state();
        !state.running && state.end.is_some_and(|end| end.outcome == Outcome::Asked)
    }

    fn start(&self, order: &Order) -> Result<(), String> {
        Agent::start(self, order)
    }

    fn report(&self) -> Value {
        let state = self.state();
        let phase = if state.running {
            "working"
        } else if self.asking() {
            "asking"
        } else {
            "idle"
        };
        let said = state.steps.iter().rev().find(|step| !step.person).map(|step| step.said.clone());
        json!({
            "state": phase,
            "task": state.task,
            "by": state.from,
            "step": state.steps.iter().filter(|step| !step.person).count(),
            "say": said,
        })
    }
}

/// The real server, as whoever is signed in.
pub struct Linked(pub Arc<Account>);

impl Server for Linked {
    fn publish(&self, share: &Value) -> Result<Vec<Command>, RoomRefusal> {
        let session = self.0.session().ok_or(RoomRefusal::SignedOut)?;
        api::publish_share(&session.server_url, &session.access_token, share)
    }

    fn report(&self, id: &str, ok: bool, message: &str) {
        if let Some(session) = self.0.session()
            && let Err(err) =
                api::report_command(&session.server_url, &session.access_token, id, ok, message)
        {
            eprintln!("The room was not told what came of a command: {err}");
        }
    }
}

/// The real screen.
pub struct Display;

impl Eyes for Display {
    fn preview(&self, display_id: u32) -> Result<Preview, String> {
        screen::preview(display_id)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::sign::Sign;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct NoSign;
    impl Sign for NoSign {
        fn show(&self, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn hide(&self) {}
    }

    /// Text, follow-up, from whom, display.
    type Given = (String, bool, Option<String>, u32);

    #[derive(Default)]
    struct FakeWorker {
        running: AtomicBool,
        asking: AtomicBool,
        orders: Mutex<Vec<Given>>,
    }
    impl Worker for Arc<FakeWorker> {
        fn running(&self) -> bool {
            self.running.load(Ordering::SeqCst)
        }
        fn asking(&self) -> bool {
            self.asking.load(Ordering::SeqCst)
        }
        fn start(&self, order: &Order) -> Result<(), String> {
            let record =
                (order.text.clone(), order.follow_up, order.from.clone(), order.display_id);
            lock(&self.orders).push(record);
            Ok(())
        }
        fn report(&self) -> Value {
            json!({ "state": "idle" })
        }
    }

    type Reports = Arc<Mutex<Vec<(String, bool, String)>>>;

    #[derive(Default)]
    struct FakeServer {
        shares: Arc<Mutex<Vec<Value>>>,
        reports: Reports,
        /// Handed out with the next publish.
        waiting: Arc<Mutex<Vec<Command>>>,
        refuse: Arc<Mutex<Option<RoomRefusal>>>,
        /// A publish of a shared screen takes this long, like a slow network.
        slow: Arc<Mutex<Duration>>,
        /// Publishes begun, finished or not.
        begun: Arc<AtomicUsize>,
    }
    impl Server for FakeServer {
        fn publish(&self, share: &Value) -> Result<Vec<Command>, RoomRefusal> {
            self.begun.fetch_add(1, Ordering::SeqCst);
            if share["sharing"] == true {
                thread::sleep(*lock(&self.slow));
            }
            lock(&self.shares).push(share.clone());
            if let Some(refusal) = lock(&self.refuse).take() {
                return Err(refusal);
            }
            Ok(lock(&self.waiting).drain(..).collect())
        }
        fn report(&self, id: &str, ok: bool, message: &str) {
            lock(&self.reports).push((id.to_owned(), ok, message.to_owned()));
        }
    }

    #[derive(Default)]
    struct FakeEyes {
        /// A new picture each time, or the same one.
        changing: AtomicBool,
        looks: AtomicUsize,
    }
    impl Eyes for Arc<FakeEyes> {
        fn preview(&self, _: u32) -> Result<Preview, String> {
            let count = self.looks.fetch_add(1, Ordering::SeqCst);
            let image = if self.changing.load(Ordering::SeqCst) {
                format!("data:image/jpeg;base64,{count}")
            } else {
                "data:image/jpeg;base64,same".to_owned()
            };
            Ok(Preview { width: 128, height: 72, image })
        }
    }

    struct World {
        room: Arc<Room>,
        controller: Arc<Controller>,
        worker: Arc<FakeWorker>,
        eyes: Arc<FakeEyes>,
        shares: Arc<Mutex<Vec<Value>>>,
        reports: Reports,
        waiting: Arc<Mutex<Vec<Command>>>,
        refuse: Arc<Mutex<Option<RoomRefusal>>>,
        slow: Arc<Mutex<Duration>>,
        begun: Arc<AtomicUsize>,
    }

    fn world() -> World {
        let controller = Controller::new(
            Err("no input here".into()),
            Arc::new(NoSign),
            "Ctrl+Shift+F12",
            Box::new(|_| {}),
        );
        let worker = Arc::new(FakeWorker::default());
        let eyes = Arc::new(FakeEyes::default());
        let server = FakeServer::default();
        let (shares, reports, waiting, refuse) = (
            server.shares.clone(),
            server.reports.clone(),
            server.waiting.clone(),
            server.refuse.clone(),
        );
        let (slow, begun) = (server.slow.clone(), server.begun.clone());
        let room = Room::new(Parts {
            device: ("device-1".into(), "Office PC".into()),
            version: "9.9.9".into(),
            controller: controller.clone(),
            worker: Box::new(worker.clone()),
            server: Box::new(server),
            eyes: Box::new(eyes.clone()),
            every: Duration::from_millis(20),
            on_change: Box::new(|_| {}),
        });
        World { room, controller, worker, eyes, shares, reports, waiting, refuse, slow, begun }
    }

    fn command(id: &str, kind: &str, text: Option<&str>) -> Command {
        Command {
            id: id.into(),
            kind: kind.into(),
            text: text.map(str::to_owned),
            by: Some("Ada".into()),
            age_ms: 100,
        }
    }

    fn eventually(what: &str, check: impl Fn() -> bool) {
        for _ in 0..300 {
            if check() {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("never: {what}");
    }

    impl World {
        fn report_of(&self, id: &str) -> (bool, String) {
            let reports = lock(&self.reports);
            let (_, ok, message) = reports.iter().find(|(seen, ..)| seen == id).unwrap();
            (*ok, message.clone())
        }
    }

    #[test]
    fn nothing_leaves_the_computer_until_the_person_shares() {
        let w = world();
        thread::sleep(Duration::from_millis(60));
        assert!(lock(&w.shares).is_empty());
        assert_eq!(w.room.allow_tasks(true).unwrap_err(), SHARE_FIRST);

        w.room.share(7);
        eventually("a publish", || lock(&w.shares).len() >= 2);
        let first = lock(&w.shares)[0].clone();
        assert_eq!(first["deviceId"], "device-1");
        assert_eq!(first["label"], "Office PC");
        assert_eq!(first["sharing"], true);
        assert_eq!(first["controlAllowed"], false);
        assert_eq!(first["capture"], "data:image/jpeg;base64,same");
        // The same picture is not sent again.
        assert_eq!(lock(&w.shares)[1]["capture"], Value::Null);
        assert!(w.room.state().published_at.is_some());

        w.room.unshare();
        eventually("the last publish", || {
            lock(&w.shares).last().is_some_and(|share| share["sharing"] == false)
        });
        let count = lock(&w.shares).len();
        thread::sleep(Duration::from_millis(80));
        assert_eq!(lock(&w.shares).len(), count, "nothing after sharing stopped");
    }

    #[test]
    fn the_word_that_sharing_stopped_comes_last() {
        let w = world();
        *lock(&w.slow) = Duration::from_millis(300);
        w.room.share(7);
        // A picture is on its way when the person stops sharing.
        eventually("a publish on its way", || w.begun.load(Ordering::SeqCst) >= 1);
        w.room.unshare();
        eventually("two publishes", || lock(&w.shares).len() >= 2);
        thread::sleep(Duration::from_millis(100));
        let shares = lock(&w.shares);
        assert_eq!(shares.len(), 2, "{shares:?}");
        assert_eq!(shares[0]["sharing"], true);
        assert_eq!(shares[1]["sharing"], false, "the room is told last that sharing stopped");
    }

    #[test]
    fn a_changed_screen_is_sent_again() {
        let w = world();
        w.eyes.changing.store(true, Ordering::SeqCst);
        w.room.share(7);
        eventually("two publishes", || lock(&w.shares).len() >= 2);
        let shares = lock(&w.shares);
        assert_ne!(shares[0]["capture"], Value::Null);
        assert_ne!(shares[1]["capture"], Value::Null);
    }

    #[test]
    fn starts_a_task_only_with_both_switches_on() {
        let w = world();
        w.room.take(command("a", "task", Some("open the mail")));
        assert!(!w.report_of("a").0);

        w.room.share(7);
        w.room.take(command("b", "task", Some("open the mail")));
        assert_eq!(w.report_of("b"), (false, TASKS_OFF.to_owned()));

        w.room.allow_tasks(true).unwrap();
        w.room.take(command("c", "task", Some("open the mail")));
        assert!(w.report_of("c").0);
        assert_eq!(
            *lock(&w.worker.orders),
            [("open the mail".to_owned(), false, Some("Ada".to_owned()), 7)]
        );
        // Taken once, however often it arrives.
        w.room.take(command("c", "task", Some("open the mail")));
        assert_eq!(lock(&w.worker.orders).len(), 1);
        assert_eq!(lock(&w.reports).len(), 3);
    }

    #[test]
    fn refuses_while_busy_late_or_over_the_limit() {
        let w = world();
        w.room.share(7);
        w.room.allow_tasks(true).unwrap();

        w.worker.running.store(true, Ordering::SeqCst);
        w.room.take(command("busy", "task", Some("x")));
        assert!(w.report_of("busy").1.contains("already at work"));
        w.worker.running.store(false, Ordering::SeqCst);

        w.room.take(Command { age_ms: MAX_AGE_MS + 1, ..command("late", "task", Some("x")) });
        assert!(w.report_of("late").1.contains("late"));

        w.room.take(command("no-question", "answer", Some("yes")));
        assert!(w.report_of("no-question").1.contains("no question"));
        w.worker.asking.store(true, Ordering::SeqCst);
        w.room.take(command("answer", "answer", Some("yes")));
        assert!(w.report_of("answer").0);
        assert!(lock(&w.worker.orders)[0].1, "an answer goes on with the task");

        for number in 1..MAX_PER_HOUR {
            w.room.take(command(&format!("t{number}"), "task", Some("x")));
        }
        w.room.take(command("over", "task", Some("x")));
        assert!(w.report_of("over").1.contains("an hour"));
        assert_eq!(lock(&w.worker.orders).len(), MAX_PER_HOUR);

        w.room.take(command("odd", "run", Some("calc")));
        assert!(!w.report_of("odd").0);
    }

    #[test]
    fn a_stop_turns_tasks_off_and_the_room_may_always_stop() {
        let w = world();
        w.room.share(7);
        w.room.allow_tasks(true).unwrap();
        w.room.take(command("stop", "stop", None));
        assert!(w.report_of("stop").0);
        assert!(!w.room.state().tasks && w.room.state().sharing);
        // A stop is carried out however late it comes.
        w.room.take(Command { age_ms: MAX_AGE_MS + 1, ..command("late-stop", "stop", None) });
        assert!(w.report_of("late-stop").0);
        w.room.allow_tasks(true).unwrap();
        w.room.tasks_off();
        assert!(!w.room.state().tasks);
        assert!(!w.controller.state().allowed);
    }

    #[test]
    fn the_room_can_pause_sharing_but_never_turn_it_on() {
        let w = world();
        w.room.take(command("p0", "pause", None));
        assert!(!w.room.state().sharing);
        w.room.share(7);
        w.room.allow_tasks(true).unwrap();
        w.room.take(command("p1", "pause", None));
        let state = w.room.state();
        assert!(!state.sharing && !state.tasks);
        assert!(lock(&w.shares).last().is_some_and(|share| share["sharing"] == false));
    }

    #[test]
    fn commands_come_with_publishes_too() {
        let w = world();
        lock(&w.waiting).push(command("w", "stop", None));
        w.room.share(7);
        eventually("the command taken", || !lock(&w.reports).is_empty());
        assert_eq!(w.room.state().log[0].text, "Ada stopped the agent");
    }

    #[test]
    fn an_old_server_or_an_ended_sign_in_turns_sharing_off() {
        let w = world();
        *lock(&w.refuse) = Some(RoomRefusal::Unsupported);
        w.room.share(7);
        eventually("sharing off", || !w.room.state().sharing);
        assert!(w.room.state().problem.unwrap().contains("does not have the device room"));

        *lock(&w.refuse) = Some(RoomRefusal::Other("down".into()));
        w.room.share(7);
        eventually("a second try", || {
            w.room.state().published_at.is_some() && w.room.state().problem.is_none()
        });
        assert!(w.room.state().sharing, "a failed publish is tried again");
    }
}
