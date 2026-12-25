//! The agent: works on a task the person gave it, step by step. It captures
//! the display, asks the model on the LuckyPlans server what to do, and does it
//! through the controller, which has the last word on every action. What comes
//! back from the server is data to check, never something to trust.

use crate::{
    account::Account,
    actions::{Action, looks_like_secret},
    api::{self, AgentError},
    controller::{Controller, Grant},
    screen::{Area, Frame},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// Captures sent for one task, or for one answer of the person to a question.
const MAX_STEPS: usize = 40;
/// As the model is told in the server's `desktop.mjs`.
const MAX_ACTIONS: usize = 5;
/// Steps in a row in which nothing could be done.
const MAX_FAILURES: usize = 4;
const MAX_TASK: usize = 1500;
const MAX_SAID: usize = 2000;

/// Looks at a screen that does not come to rest, before it is taken as it is.
const MAX_LOOKS: usize = 12;
/// Told to the server's prompt with every step: this app knows the actions it
/// marks with `v2` (drag, triple_click, middle_click, zoom, hold, times,
/// scrolling sideways). An older app sends no such line.
const KNOWS: &str = "Actions: v2";

const STOPPED: &str = "Stopped.";

/// What the agent thinks with: the server, or a fake one in tests.
pub trait Mind: Send + Sync {
    /// Forgets the task before.
    fn forget(&self) -> Result<(), String>;
    /// Waits for the answer to one step, as long as it is `wanted`.
    fn decide(
        &self,
        text: &str,
        capture: &str,
        wanted: &dyn Fn() -> bool,
    ) -> Result<String, String>;
}

/// The screen it works on.
pub trait Stage: Send + Sync {
    /// Takes our own window away: the agent must not use it.
    fn clear(&self);
    fn restore(&self);
    /// The display as it is now, or a part of it (see `screen::look`).
    fn look(&self, display_id: u32, part: Option<Area>) -> Result<Frame, String>;
}

#[derive(Clone, Debug, Serialize)]
pub struct Done {
    text: String,
    error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Step {
    /// The person's words, and not the agent's.
    pub(crate) person: bool,
    /// For the person's words: the admin who wrote them in the device room.
    pub(crate) from: Option<String>,
    pub(crate) said: String,
    actions: Vec<Done>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    /// It has a question, or needs the person to do something.
    Asked,
    Stopped,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct End {
    pub(crate) outcome: Outcome,
    text: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct AgentState {
    pub(crate) running: bool,
    pub(crate) task: Option<String>,
    /// The admin who gave the task in the device room; none when it was typed here.
    pub(crate) from: Option<String>,
    /// Oldest first.
    pub(crate) steps: Vec<Step>,
    /// How the last run ended.
    pub(crate) end: Option<End>,
}

type OnChange = Box<dyn Fn(&AgentState) + Send + Sync>;

pub struct Agent {
    state: Mutex<AgentState>,
    controller: Arc<Controller>,
    mind: Box<dyn Mind>,
    stage: Box<dyn Stage>,
    /// How long the screen gets to begin reacting to what was done. After
    /// that the agent waits until it has come to rest (see `settled`).
    settle: Duration,
    on_change: OnChange,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the person asks for.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub text: String,
    pub display_id: u32,
    /// The person agreed that captures go to the server.
    pub share_captures: bool,
    /// An answer or addition to the task before, and not a new task.
    pub follow_up: bool,
    /// The admin who gave it in the device room (room.rs). Never from the window.
    #[serde(skip)]
    pub from: Option<String>,
}

impl Agent {
    pub fn new(
        controller: Arc<Controller>,
        mind: Box<dyn Mind>,
        stage: Box<dyn Stage>,
        settle: Duration,
        on_change: OnChange,
    ) -> Arc<Self> {
        Arc::new(Self { state: Mutex::default(), controller, mind, stage, settle, on_change })
    }

    pub fn state(&self) -> AgentState {
        lock(&self.state).clone()
    }

    /// Whether it works on a task, also while it is ending.
    pub fn running(&self) -> bool {
        lock(&self.state).running
    }

    /// Takes control and goes to work on a thread of its own. Errors are fit to show.
    pub fn start(self: &Arc<Self>, order: &Order) -> Result<(), String> {
        let text = order.text.trim();
        if text.is_empty() {
            return Err("Say what to do.".to_owned());
        }
        if text.chars().count() > MAX_TASK {
            return Err(format!("A task is at most {MAX_TASK} characters."));
        }
        if looks_like_secret(text) {
            return Err(
                "That looks like a private key or a recovery phrase: never give it to anyone."
                    .to_owned(),
            );
        }
        if !order.share_captures {
            return Err("The agent cannot work without seeing the screen.".to_owned());
        }
        let follow_up = {
            let mut state = lock(&self.state);
            if state.running {
                return Err("The agent is already at work.".to_owned());
            }
            state.running = true;
            order.follow_up && state.task.is_some()
        };
        let ready = if follow_up { Ok(()) } else { self.mind.forget() };
        let grant = match ready.and_then(|()| self.controller.allow_agent()) {
            Ok(grant) => grant,
            Err(reason) => {
                lock(&self.state).running = false;
                return Err(reason);
            }
        };
        self.change(|state| {
            state.end = None;
            let from = order.from.clone();
            if follow_up {
                state.steps.push(Step {
                    person: true,
                    from,
                    said: text.to_owned(),
                    actions: vec![],
                });
            } else {
                state.task = Some(text.to_owned());
                state.from = from;
                state.steps.clear();
            }
        });
        let (agent, display_id) = (Arc::clone(self), order.display_id);
        let said = follow_up.then(|| text.to_owned());
        thread::spawn(move || {
            let mut finish = Finish { agent: &agent, grant, end: None };
            finish.end = Some(agent.work(grant, display_id, said.as_deref()));
        });
        Ok(())
    }

    fn work(&self, grant: Grant, display_id: u32, said: Option<&str>) -> End {
        let end = |outcome, text: String| End { outcome, text };
        let wanted = || self.controller.holds(grant);
        let task = self.state().task.unwrap_or_default();
        self.stage.clear();
        let mut news = String::new();
        let mut failures = 0;
        // The part of the display the agent asked to see more closely, once.
        let mut closer: Option<Area> = None;
        for number in 1..=MAX_STEPS {
            // First, so a display that came since has the sign before anything is done there.
            self.controller.renew_sign();
            let seen = self.settled(display_id, closer.take(), &wanted);
            if !wanted() {
                return end(Outcome::Stopped, STOPPED.to_owned());
            }
            let seen = seen.and_then(|frame| Ok((frame.capture(display_id)?, frame)));
            let (capture, frame) = match seen {
                Ok(seen) => seen,
                Err(reason) => return end(Outcome::Failed, reason),
            };
            self.controller.saw(frame.clone());
            let text = describe_step(number, &task, said, &frame, &news);
            let reply = self.mind.decide(&text, &capture.image, &wanted);
            if !wanted() {
                return end(Outcome::Stopped, STOPPED.to_owned());
            }
            let reply = match reply {
                Ok(reply) => reply,
                Err(reason) => return end(Outcome::Failed, reason),
            };
            let (said, actions) = match read_reply(&reply) {
                Ok(Reply { said, next: Next::Act(actions) }) => (said, actions),
                Ok(Reply { said, next: Next::End(outcome) }) => return end(outcome, said),
                Err(reason) => {
                    news = format!("Your reply could not be used: {reason}");
                    failures += 1;
                    if failures >= MAX_FAILURES {
                        return end(Outcome::Failed, "The agent gave no usable answer.".to_owned());
                    }
                    continue;
                }
            };
            let done;
            (done, closer) = self.act(grant, display_id, &frame, actions, &wanted);
            news = tell(&done);
            failures = if done.first().is_some_and(|done| done.error.is_none()) {
                0
            } else {
                failures + 1
            };
            let reason = done.last().and_then(|done| done.error.clone());
            self.change(|state| {
                state.steps.push(Step { person: false, from: None, said, actions: done });
            });
            if !wanted() {
                return end(Outcome::Stopped, STOPPED.to_owned());
            }
            if failures >= MAX_FAILURES {
                let reason = reason.unwrap_or_default();
                return end(Outcome::Failed, format!("The agent did not get further: {reason}"));
            }
        }
        end(
            Outcome::Failed,
            format!("Not finished after {MAX_STEPS} steps. Continue if it was on its way."),
        )
    }

    /// The screen once it has come to rest: what the agent did may still be
    /// loading, opening or unfolding, and a capture of that is half the truth.
    /// A quiet screen costs a moment; one that never rests (a film, say) is
    /// taken as it is after `MAX_LOOKS` looks (about 3 seconds).
    fn settled(
        &self,
        display_id: u32,
        part: Option<Area>,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Frame, String> {
        self.rest(self.settle, wanted);
        let mut frame = self.stage.look(display_id, part)?;
        for _ in 1..MAX_LOOKS {
            if !wanted() {
                break;
            }
            self.rest(self.settle / 2, wanted);
            let next = self.stage.look(display_id, part)?;
            let resting = !frame.moving(&next);
            frame = next;
            if resting {
                break;
            }
        }
        Ok(frame)
    }

    /// Does the actions in turn, up to the first that fails. Also says which
    /// part of the display the agent wants to see more closely next.
    fn act(
        &self,
        grant: Grant,
        display_id: u32,
        seen: &Frame,
        actions: Vec<Value>,
        wanted: &dyn Fn() -> bool,
    ) -> (Vec<Done>, Option<Area>) {
        let mut done = Vec::new();
        let mut closer = None;
        for (index, value) in actions.into_iter().enumerate() {
            if index > 0 {
                self.rest(self.settle / 4, wanted);
            }
            let (text, result) = match Move::parse(value, &seen.capture_id) {
                Err(reason) => ("unknown action".to_owned(), Err(reason)),
                Ok(Move::Wait(seconds)) => {
                    self.rest(Duration::from_secs(seconds), wanted);
                    (format!("wait {seconds} s"), Ok(()))
                }
                // Nothing is done on the computer: the next capture shows that part.
                Ok(Move::Zoom { x, y, width, height }) => {
                    closer = seen.part(x, y, width, height);
                    let result = closer.map(|_| ()).ok_or_else(|| {
                        "That part is not inside the capture, or smaller than 16 pixels.".to_owned()
                    });
                    (format!("zoom to {width} x {height} at {x}, {y}"), result)
                }
                Ok(Move::Act(action)) => {
                    // Deciding took seconds: what it decided on must still be there.
                    // Later actions of the same answer change the screen themselves.
                    let current =
                        if index == 0 { self.still(display_id, seen, &action) } else { Ok(()) };
                    (
                        action.describe(),
                        current.and_then(|()| self.controller.run_for(grant, &action)),
                    )
                }
            };
            let failed = result.is_err();
            done.push(Done { text, error: result.err() });
            // After a zoom the agent has to look first.
            if failed || closer.is_some() {
                break;
            }
        }
        (done, closer)
    }

    fn still(&self, display_id: u32, seen: &Frame, action: &Action) -> Result<(), String> {
        let now = self.stage.look(display_id, seen.part)?;
        let points = action.points();
        let changed = if points.is_empty() {
            seen.changed(&now, None)
        } else {
            points.into_iter().any(|point| seen.changed(&now, Some(point)))
        };
        if changed {
            return Err("The screen changed since the capture: decide again.".to_owned());
        }
        Ok(())
    }

    fn rest(&self, time: Duration, wanted: &dyn Fn() -> bool) {
        let until = Instant::now() + time;
        while wanted() && Instant::now() < until {
            thread::sleep(time.min(Duration::from_millis(100)));
        }
    }

    fn change(&self, work: impl FnOnce(&mut AgentState)) {
        work(&mut lock(&self.state));
        (self.on_change)(&self.state());
    }
}

/// Ends a run, also when it panicked: control goes off and our window comes back.
struct Finish<'a> {
    agent: &'a Agent,
    grant: Grant,
    end: Option<End>,
}

impl Drop for Finish<'_> {
    fn drop(&mut self) {
        self.agent.controller.release(self.grant);
        let end = self.end.take().unwrap_or_else(|| End {
            outcome: Outcome::Failed,
            text: "The agent ended because of an error in this app.".to_owned(),
        });
        self.agent.change(|state| {
            state.running = false;
            state.end = Some(end);
        });
        self.agent.stage.restore();
    }
}

fn describe_step(
    number: usize,
    task: &str,
    said: Option<&str>,
    frame: &Frame,
    news: &str,
) -> String {
    let mut text = format!("Step {number} of at most {MAX_STEPS}.\nTask: {task}");
    if let Some(said) = said {
        text += &format!("\nThe person says: {said}");
    }
    text += &format!("\nCapture: {} x {} pixels.", frame.width, frame.height);
    if frame.part.is_some() {
        text += " It shows only the part you zoomed to: points are pixels of this capture.";
    }
    text += &format!("\n{KNOWS}");
    if !news.is_empty() {
        text += &format!("\nSince the capture before:\n{news}");
    }
    text
}

fn tell(done: &[Done]) -> String {
    let line = |(index, Done { text, error }): (usize, &Done)| {
        let result = error.as_deref().map_or("done", |reason| reason);
        format!("{}. {text}: {result}", index + 1)
    };
    done.iter().enumerate().map(line).collect::<Vec<_>>().join("\n")
}

enum Next {
    Act(Vec<Value>),
    End(Outcome),
}

struct Reply {
    said: String,
    next: Next,
}

fn read_reply(reply: &str) -> Result<Reply, String> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(default)]
        say: String,
        #[serde(default)]
        actions: Vec<Value>,
        status: Option<String>,
    }
    const SHAPE: &str = "end it with one json block, as described.";
    let block = reply.rsplit_once("```json").map_or(reply, |(_, block)| block);
    let object = block.find('{').zip(block.rfind('}')).and_then(|(from, to)| block.get(from..=to));
    let raw: Raw =
        object.and_then(|object| serde_json::from_str(object).ok()).ok_or(SHAPE.to_owned())?;
    let next = match (raw.status.as_deref(), raw.actions.len()) {
        (Some("done"), 0) => Next::End(Outcome::Done),
        (Some("ask"), 0) => Next::End(Outcome::Asked),
        (None, 1..=MAX_ACTIONS) => Next::Act(raw.actions),
        (None, length) if length > MAX_ACTIONS => {
            return Err(format!("at most {MAX_ACTIONS} actions."));
        }
        _ => return Err(SHAPE.to_owned()),
    };
    Ok(Reply { said: raw.say.trim().chars().take(MAX_SAID).collect(), next })
}

enum Move {
    Wait(u64),
    /// A rectangle of the capture to see more closely.
    Zoom {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Act(Action),
}

impl Move {
    fn parse(mut value: Value, capture_id: &str) -> Result<Self, String> {
        if value["type"] == "wait" {
            return value["seconds"]
                .as_u64()
                .filter(|seconds| (1..=10).contains(seconds))
                .map(Self::Wait)
                .ok_or("A wait is 1 to 10 whole seconds.".to_owned());
        }
        if value["type"] == "zoom" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Zoom {
                #[serde(rename = "type")]
                _type: String,
                x: u32,
                y: u32,
                width: u32,
                height: u32,
            }
            return serde_json::from_value(value)
                .map(|Zoom { x, y, width, height, .. }| Self::Zoom { x, y, width, height })
                .map_err(|_| {
                    "A zoom has x, y, width and height in pixels of the capture.".to_owned()
                });
        }
        // Always the capture it was asked about, whatever it says itself.
        if let Some(fields) = value.as_object_mut() {
            fields.insert("captureId".to_owned(), capture_id.into());
        }
        Action::parse(value).map(Self::Act)
    }
}

/// The model on a research node, asked through the person's LuckyPlans server.
pub struct ServerMind {
    pub account: Arc<Account>,
    /// This computer's id in the device room: it has its own conversation.
    pub device_id: String,
}

/// How long one step may take, with a node that has to start the agent first.
const PATIENCE: Duration = Duration::from_secs(300);
/// How often it looks for the answer: at first, and once the answer takes long.
const EAGER: Duration = Duration::from_millis(300);
const PATIENT: Duration = Duration::from_secs(1);
const EAGER_FOR: Duration = Duration::from_secs(30);
/// How long the server may be out of reach in between.
const MAX_OUTAGE: Duration = Duration::from_secs(30);

impl Mind for ServerMind {
    fn forget(&self) -> Result<(), String> {
        let session = self.account.session().ok_or("Sign in first.")?;
        api::reset_agent(&session.server_url, &session.access_token, &self.device_id)
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn decide(
        &self,
        text: &str,
        capture: &str,
        wanted: &dyn Fn() -> bool,
    ) -> Result<String, String> {
        let session = self.account.session().ok_or("You are signed out.")?;
        let (url, token) = (&session.server_url, &session.access_token);
        let device = &self.device_id;
        let asked =
            api::ask_agent(url, token, device, text, capture).map_err(|err| err.to_string())?;
        let question = asked.messages.last().map(|turn| turn.id.clone()).unwrap_or_default();
        let started = Instant::now();
        let mut heard = Instant::now();
        while wanted() {
            // Most answers come within seconds: ask often at first, so none waits for us.
            thread::sleep(if started.elapsed() < EAGER_FOR { EAGER } else { PATIENT });
            let now = match api::read_agent(url, token, device) {
                Ok(now) => now,
                Err(AgentError::Failed(_)) if heard.elapsed() < MAX_OUTAGE => continue,
                Err(err) => return Err(err.to_string()),
            };
            heard = Instant::now();
            let now = now.filter(|now| now.id == asked.id).ok_or(
                "This conversation was closed, perhaps by a task on another computer of yours.",
            )?;
            if now.status == "problem" {
                let reason = now.problem.unwrap_or_default();
                return Err(format!("The agent could not start on its node. {reason}"));
            }
            let reply = now.messages.into_iter().find(|turn| turn.id == question);
            if let Some(reply) = reply.and_then(|turn| turn.reply) {
                return Ok(reply);
            }
            if started.elapsed() > PATIENCE {
                return Err("The agent did not answer for 5 minutes.".to_owned());
            }
        }
        Err(STOPPED.to_owned())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        actions::Keys,
        input::{InputDriver, MouseButton},
        sign::Sign,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    type Log = Arc<Mutex<Vec<String>>>;

    struct Hands(Log);
    impl InputDriver for Hands {
        fn move_to(&mut self, x: i32, y: i32) -> Result<(), String> {
            lock(&self.0).push(format!("move {x} {y}"));
            Ok(())
        }
        fn location(&mut self) -> Result<(i32, i32), String> {
            Ok((0, 0))
        }
        fn pass_by(&mut self, _: i32, _: i32) -> Result<(), String> {
            Ok(())
        }
        fn button(&mut self, _: MouseButton, down: bool) -> Result<(), String> {
            if down {
                lock(&self.0).push("click".into());
            }
            Ok(())
        }
        fn scroll(&mut self, _: i32, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn modifier(&mut self, _: crate::actions::Modifier, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn type_char(&mut self, char: char) -> Result<(), String> {
            lock(&self.0).push(char.to_string());
            Ok(())
        }
        fn press(&mut self, _: &Keys) -> Result<(), String> {
            Ok(())
        }
    }

    struct NoSign;
    impl Sign for NoSign {
        fn show(&self, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn hide(&self) {}
    }

    type Answer = Box<dyn FnMut(usize, &str) -> Result<String, String> + Send>;

    /// Answers from a function, and keeps what it was asked.
    struct FakeMind {
        answer: Mutex<Answer>,
        asked: Log,
    }
    impl Mind for FakeMind {
        fn forget(&self) -> Result<(), String> {
            lock(&self.asked).push("forget".into());
            Ok(())
        }
        fn decide(&self, text: &str, _: &str, _: &dyn Fn() -> bool) -> Result<String, String> {
            let number = {
                let mut asked = lock(&self.asked);
                asked.push(text.to_owned());
                asked.len()
            };
            (*lock(&self.answer))(number, text)
        }
    }

    /// A 100 x 50 screen in one colour.
    #[derive(Default)]
    struct FakeStage {
        away: Arc<AtomicBool>,
        colours: Arc<Mutex<Vec<u8>>>,
        /// The part every look asked for.
        parts: Arc<Mutex<Vec<Option<Area>>>>,
    }
    impl Stage for FakeStage {
        fn clear(&self) {
            self.away.store(true, Ordering::SeqCst);
        }
        fn restore(&self) {
            self.away.store(false, Ordering::SeqCst);
        }
        fn look(&self, _: u32, part: Option<Area>) -> Result<Frame, String> {
            let colour = lock(&self.colours).pop().unwrap_or(0);
            lock(&self.parts).push(part);
            let screen = part.unwrap_or(Area { x: 0, y: 0, width: 100, height: 50 });
            let (width, height) = (screen.width, screen.height);
            Ok(Frame {
                capture_id: uuid::Uuid::new_v4().to_string(),
                taken_at: Instant::now(),
                width,
                height,
                screen,
                part,
                picture: Arc::new(image::RgbImage::from_pixel(
                    width,
                    height,
                    image::Rgb([colour; 3]),
                )),
            })
        }
    }

    struct World {
        agent: Arc<Agent>,
        controller: Arc<Controller>,
        hands: Log,
        asked: Log,
        away: Arc<AtomicBool>,
        colours: Arc<Mutex<Vec<u8>>>,
        parts: Arc<Mutex<Vec<Option<Area>>>>,
    }

    fn world(answer: impl FnMut(usize, &str) -> Result<String, String> + Send + 'static) -> World {
        let (hands, asked) = (Log::default(), Log::default());
        let controller = Controller::new(
            Ok(Box::new(Hands(hands.clone()))),
            Arc::new(NoSign),
            "Ctrl+Shift+F12",
            Box::new(|_| {}),
        );
        let stage = FakeStage::default();
        let (away, colours) = (stage.away.clone(), stage.colours.clone());
        let parts = stage.parts.clone();
        let mind = FakeMind { answer: Mutex::new(Box::new(answer)), asked: asked.clone() };
        let agent = Agent::new(
            controller.clone(),
            Box::new(mind),
            Box::new(stage),
            Duration::from_millis(1),
            Box::new(|_| {}),
        );
        World { agent, controller, hands, asked, away, colours, parts }
    }

    fn order(text: &str) -> Order {
        Order {
            text: text.into(),
            display_id: 1,
            share_captures: true,
            follow_up: false,
            from: None,
        }
    }

    impl World {
        /// Waits for the end, and checks what holds after every run.
        fn end(&self) -> End {
            for _ in 0..500 {
                let state = self.agent.state();
                if !state.running && !self.away.load(Ordering::SeqCst) {
                    assert!(!self.controller.state().agent);
                    return state.end.unwrap();
                }
                thread::sleep(Duration::from_millis(10));
            }
            panic!("the agent never ended");
        }
    }

    const CLICK: &str = r#"{"say":"I click.","actions":[{"type":"click","x":10,"y":20}]}"#;

    #[test]
    fn works_in_steps_until_it_is_done() {
        let w = world(|number, _| {
            Ok(match number {
                2 => r#"Fine. ```json
                    {"say":"I type.","actions":[{"type":"click","x":10,"y":20},{"type":"type","text":"hi"}]}
                    ```"#,
                _ => r#"{"say":"It says hi.","status":"done"}"#,
            }
            .to_owned())
        });
        w.agent.start(&order("write hi")).unwrap();
        assert_eq!(w.end(), End { outcome: Outcome::Done, text: "It says hi.".into() });
        assert_eq!(*lock(&w.hands), ["move 10 20", "click", "h", "i"]);
        let asked = lock(&w.asked);
        assert_eq!(asked[0], "forget");
        assert!(asked[1].contains("Task: write hi\nCapture: 100 x 50 pixels.\nActions: v2"));
        assert!(asked[2].contains("1. click at 10, 20: done\n2. type 2 characters: done"));
        assert!(!w.controller.state().allowed);
    }

    #[test]
    fn a_question_is_answered_in_the_same_conversation() {
        let w = world(|_, text| {
            Ok(if text.contains("The person says: yes") {
                r#"{"say":"Sent.","status":"done"}"#
            } else {
                r#"{"say":"Shall I send it?","status":"ask"}"#
            }
            .to_owned())
        });
        w.agent.start(&order("send it")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Asked);
        w.agent.start(&Order { follow_up: true, ..order("yes") }).unwrap();
        assert_eq!(w.end().outcome, Outcome::Done);
        let asked = lock(&w.asked);
        assert_eq!(asked.iter().filter(|text| *text == "forget").count(), 1);
        assert!(asked[2].contains("Task: send it\nThe person says: yes"));
    }

    #[test]
    fn does_not_act_on_a_screen_that_changed() {
        let w = world(|number, _| {
            Ok(if number == 2 { CLICK } else { r#"{"say":"","status":"ask"}"# }.to_owned())
        });
        // Taken from the end: the screen rests in black for the capture (two
        // looks), and the look before the click is white.
        *lock(&w.colours) = vec![255, 0, 0];
        w.agent.start(&order("click")).unwrap();
        w.end();
        assert!(lock(&w.hands).is_empty());
        assert!(lock(&w.asked)[2].contains("The screen changed"));
    }

    #[test]
    fn captures_the_screen_once_it_has_come_to_rest() {
        let w = world(|_, _| Ok(r#"{"say":"","status":"done"}"#.to_owned()));
        // Taken from the end: something is still opening for two looks.
        *lock(&w.colours) = vec![200, 200, 100, 0];
        w.agent.start(&order("look")).unwrap();
        w.end();
        assert_eq!(lock(&w.parts).len(), 4);

        // A screen that never rests is taken as it is, and the agent goes on.
        let w = world(|_, _| Ok(r#"{"say":"","status":"done"}"#.to_owned()));
        *lock(&w.colours) = (0..40).map(|look| if look % 2 == 0 { 0 } else { 255 }).collect();
        w.agent.start(&order("look")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Done);
        assert_eq!(lock(&w.parts).len(), MAX_LOOKS);
    }

    #[test]
    fn looks_closer_at_a_part_and_acts_on_what_it_sees_there() {
        let w = world(|number, text| {
            Ok(match number {
                2 => r#"{"say":"I look closer.","actions":[{"type":"zoom","x":50,"y":20,"width":40,"height":20},{"type":"click","x":1,"y":1}]}"#,
                3 => {
                    assert!(text.contains("Capture: 40 x 20 pixels. It shows only the part"));
                    assert!(text.contains("1. zoom to 40 x 20 at 50, 20: done"), "{text}");
                    r#"{"say":"I click it.","actions":[{"type":"click","x":10,"y":5}]}"#
                }
                4 => {
                    assert!(text.contains("Capture: 100 x 50 pixels.\nActions"), "{text}");
                    r#"{"say":"","actions":[{"type":"zoom","x":90,"y":20,"width":40,"height":20}]}"#
                }
                _ => {
                    assert!(text.contains("not inside the capture"), "{text}");
                    r#"{"say":"Done.","status":"done"}"#
                }
            }
            .to_owned())
        });
        w.agent.start(&order("click the small thing")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Done);
        // The click after the zoom was not done; the one decided on the part lands in it.
        assert_eq!(*lock(&w.hands), ["move 60 25", "click"]);
        let part = Some(Area { x: 50, y: 20, width: 40, height: 20 });
        let parts = lock(&w.parts);
        // Two looks until the screen rests, and one before the click, all at that part.
        assert_eq!(parts[..2], [None, None]);
        assert_eq!(parts[2..5], [part, part, part]);
        assert!(parts[5..].iter().all(Option::is_none));
    }

    #[test]
    fn stops_when_the_person_stops_it_also_while_it_thinks() {
        let control: Arc<Mutex<Option<Arc<Controller>>>> = Arc::default();
        let inside = control.clone();
        let w = world(move |_, _| {
            let controller = lock(&inside).clone().unwrap();
            controller.stop();
            // Control the person takes for themselves is not the agent's.
            controller.allow().unwrap();
            Ok(CLICK.to_owned())
        });
        *lock(&control) = Some(w.controller.clone());
        w.agent.start(&order("click")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Stopped);
        assert!(lock(&w.hands).is_empty());
        assert!(w.controller.state().allowed);
    }

    #[test]
    fn gives_up_after_useless_answers_and_a_panic_leaves_nothing_on() {
        let w = world(|_, _| Ok("I would rather not.".to_owned()));
        w.agent.start(&order("click")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Failed);
        assert_eq!(lock(&w.asked).len(), 1 + MAX_FAILURES);

        let w = world(|_, _| panic!("on purpose"));
        w.agent.start(&order("click")).unwrap();
        assert_eq!(w.end().outcome, Outcome::Failed);
        assert!(!w.controller.state().allowed);
    }

    #[test]
    fn starts_only_with_a_task_and_the_persons_consent() {
        let w = world(|_, _| Ok(CLICK.to_owned()));
        assert!(w.agent.start(&order("  ")).is_err());
        assert!(w.agent.start(&order(&"ab".repeat(32))).unwrap_err().contains("private key"));
        let unseen = Order { share_captures: false, ..order("click") };
        assert!(w.agent.start(&unseen).unwrap_err().contains("seeing"));
        assert!(lock(&w.asked).is_empty() && !w.controller.state().allowed);
    }

    #[test]
    fn reads_only_what_it_knows() {
        let next = |reply: &str| read_reply(reply).map(|reply| reply.next);
        assert!(matches!(next(CLICK), Ok(Next::Act(actions)) if actions.len() == 1));
        assert!(next(r#"{"say":"x","actions":[]}"#).is_err());
        assert!(next(r#"{"say":"x","status":"maybe"}"#).is_err());
        assert!(next(r#"{"actions":[{"type":"wait"}],"status":"done"}"#).is_err());
        assert!(next(&format!(r#"{{"actions":[{}1]}}"#, "1,".repeat(5))).is_err());

        let parse = |value| Move::parse(value, "a");
        assert!(matches!(parse(serde_json::json!({"type":"wait","seconds":3})), Ok(Move::Wait(3))));
        assert!(parse(serde_json::json!({"type":"wait","seconds":60})).is_err());
        assert!(parse(serde_json::json!({"type":"run","command":"calc"})).is_err());
        assert!(matches!(
            parse(serde_json::json!({"type":"zoom","x":1,"y":2,"width":30,"height":40})),
            Ok(Move::Zoom { x: 1, y: 2, width: 30, height: 40 })
        ));
        assert!(parse(serde_json::json!({"type":"zoom","x":1,"y":2})).is_err());
        assert!(
            parse(serde_json::json!({"type":"zoom","x":1,"y":2,"width":3,"height":4,"to":1}))
                .is_err()
        );
        let Ok(Move::Act(action)) =
            parse(serde_json::json!({"type":"type","text":"x","captureId":"other"}))
        else {
            panic!("a valid action")
        };
        assert_eq!(action.capture_id(), "a");
    }
}
