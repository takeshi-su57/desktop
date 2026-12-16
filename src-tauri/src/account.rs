//! Who is signed in, and the live link that stays open while they are. The
//! token never leaves the core: the window only gets `AccountState`.

use crate::api::{self, Command, LinkEnd, ServerStatus, SignedIn};
use serde::{Deserialize, Serialize};
use std::{
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// Waits between attempts to get a lost link back.
const RETRY: [u64; 6] = [1, 2, 5, 10, 30, 60];

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// The server this token belongs to. It is never sent to another one.
    pub server_url: String,
    pub email: String,
    pub display_name: Option<String>,
    pub access_token: String,
}

/// Where a session is kept between two starts.
pub trait Vault: Send {
    fn load(&self) -> Option<Session>;
    fn save(&self, session: &Session) -> Result<(), String>;
    fn clear(&self);
}

/// The system's own credential store: Credential Manager on Windows, the
/// Secret Service (GNOME Keyring, KWallet) on Linux.
pub struct Keychain;

impl Keychain {
    fn entry() -> Result<keyring::Entry, String> {
        keyring::Entry::new("xyz.luckyplans.desktop", "session").map_err(|err| err.to_string())
    }
}

impl Vault for Keychain {
    fn load(&self) -> Option<Session> {
        serde_json::from_slice(&Self::entry().ok()?.get_secret().ok()?).ok()
    }

    fn save(&self, session: &Session) -> Result<(), String> {
        let bytes = serde_json::to_vec(session).map_err(|err| err.to_string())?;
        Self::entry()?.set_secret(&bytes).map_err(|err| err.to_string())
    }

    fn clear(&self) {
        match Self::entry().map(|entry| entry.delete_credential()) {
            Ok(Err(keyring::Error::NoEntry)) | Ok(Ok(())) | Err(_) => {}
            Ok(Err(err)) => eprintln!("The saved sign-in could not be removed: {err}"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case", rename_all_fields = "camelCase")]
pub enum Link {
    #[default]
    Off,
    Connecting,
    Connected {
        version: String,
        run_state: String,
    },
    /// Lost; tried again after `retry_seconds`.
    Waiting {
        reason: String,
        retry_seconds: u64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    /// None when nobody is signed in.
    pub email: Option<String>,
    pub display_name: Option<String>,
    /// Whether the sign-in is kept for the next start.
    pub remembered: bool,
    pub link: Link,
    /// Why the person has to sign in again, if so.
    pub notice: Option<String>,
}

#[derive(Default)]
struct Memory {
    state: AccountState,
    session: Option<Session>,
    /// Goes up with every sign-in and sign-out. Work started under an older
    /// number (a slow sign-in, a link) must not change anything any more.
    turn: u64,
}

type OnChange = Box<dyn Fn(&AccountState) + Send + Sync>;
/// This computer's id in the device room, and who takes its commands.
type CommandSink = (String, Box<dyn Fn(Command) + Send + Sync>);

pub struct Account {
    memory: Mutex<Memory>,
    /// Held while the saved session is read or changed.
    vault: Mutex<Box<dyn Vault>>,
    on_change: OnChange,
    commands: OnceLock<CommandSink>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Account {
    pub fn new(vault: Box<dyn Vault>, on_change: OnChange) -> Arc<Self> {
        Arc::new(Self {
            memory: Mutex::default(),
            vault: Mutex::new(vault),
            on_change,
            commands: OnceLock::new(),
        })
    }

    /// The link also listens for the device room's commands to this computer,
    /// from the next time it connects. Set once.
    pub fn take_commands(&self, device_id: String, sink: Box<dyn Fn(Command) + Send + Sync>) {
        let _ = self.commands.set((device_id, sink));
    }

    pub fn state(&self) -> AccountState {
        lock(&self.memory).state.clone()
    }

    /// Who to ask the server as. For the core only: it holds the token.
    pub fn session(&self) -> Option<Session> {
        lock(&self.memory).session.clone()
    }

    /// Picks up the sign-in of the last time, if it is for this server. The
    /// credential store may ask the person something, so call it off the
    /// window's thread.
    pub fn resume(self: &Arc<Self>, server_url: &str) {
        let turn = self.turn();
        let vault = lock(&self.vault);
        let Some(session) = vault.load() else { return };
        if session.server_url == server_url {
            self.begin(turn, session, true);
        } else {
            vault.clear();
        }
    }

    /// Errors are fit to show. The password is not kept.
    pub fn sign_in(
        self: &Arc<Self>,
        server_url: &str,
        email: &str,
        password: &str,
    ) -> Result<(), String> {
        let email = email.trim();
        if email.is_empty() || password.is_empty() {
            return Err("Enter your email and password.".to_owned());
        }
        let turn = self.turn();
        let SignedIn { access_token, display_name } = api::sign_in(server_url, email, password)?;
        let session = Session {
            server_url: server_url.to_owned(),
            email: email.to_owned(),
            display_name,
            access_token,
        };

        let cancelled = || Err("The sign-in was cancelled.".to_owned());
        let vault = lock(&self.vault);
        if self.turn() != turn {
            return cancelled();
        }
        let saved = vault.save(&session);
        if let Err(err) = &saved {
            eprintln!("The sign-in is not kept for the next start: {err}");
        }
        if self.begin(turn, session, saved.is_ok()) {
            return Ok(());
        }
        vault.clear();
        cancelled()
    }

    /// Ends the link and forgets the token, here and in the credential store.
    pub fn sign_out(&self) {
        self.end(None, None);
    }

    fn turn(&self) -> u64 {
        lock(&self.memory).turn
    }

    /// Signed in, unless something else happened since `turn`.
    fn begin(self: &Arc<Self>, turn: u64, session: Session, remembered: bool) -> bool {
        let turn = {
            let mut memory = lock(&self.memory);
            if memory.turn != turn {
                return false;
            }
            memory.turn += 1;
            memory.session = Some(session.clone());
            memory.state = AccountState {
                email: Some(session.email.clone()),
                display_name: session.display_name.clone(),
                remembered,
                link: Link::Connecting,
                notice: None,
            };
            memory.turn
        };
        self.tell();
        let account = Arc::clone(self);
        thread::spawn(move || account.keep_link(turn, &session));
        true
    }

    /// Signed out; with `only`, unless something else happened since that turn.
    fn end(&self, only: Option<u64>, notice: Option<&str>) {
        {
            let mut memory = lock(&self.memory);
            if only.is_some_and(|turn| memory.turn != turn) {
                return;
            }
            memory.turn += 1;
            memory.session = None;
            memory.state =
                AccountState { notice: notice.map(str::to_owned), ..AccountState::default() };
        }
        self.tell();
        let vault = lock(&self.vault);
        // Someone may have signed in again while this waited: theirs stays.
        if self.state().email.is_none() {
            vault.clear();
        }
    }

    fn keep_link(&self, turn: u64, session: &Session) {
        let wanted = || self.turn() == turn;
        let mut attempt = 0;
        while wanted() {
            let commands = self.commands.get().map(|(id, sink)| {
                let take: &dyn Fn(Command) = &**sink;
                (id.as_str(), take)
            });
            let end = api::listen(
                &session.server_url,
                &session.access_token,
                &wanted,
                &mut |status| {
                    attempt = 0;
                    let ServerStatus { version, run_state } = status;
                    self.set_link(turn, Link::Connected { version, run_state });
                },
                commands,
            );
            let reason = match end {
                LinkEnd::Stopped => return,
                LinkEnd::Refused => {
                    return self.end(Some(turn), Some("Your sign-in has ended. Sign in again."));
                }
                LinkEnd::Finished => "The server ended the link.".to_owned(),
                LinkEnd::Lost(reason) => reason,
            };
            let retry_seconds = RETRY[attempt.min(RETRY.len() - 1)];
            attempt += 1;
            self.set_link(turn, Link::Waiting { reason, retry_seconds });
            let until = Instant::now() + Duration::from_secs(retry_seconds);
            while wanted() && Instant::now() < until {
                thread::sleep(Duration::from_millis(100));
            }
            self.set_link(turn, Link::Connecting);
        }
    }

    fn set_link(&self, turn: u64, link: Link) {
        {
            let mut memory = lock(&self.memory);
            if memory.turn != turn || memory.state.link == link {
                return;
            }
            memory.state.link = link;
        }
        self.tell();
    }

    fn tell(&self) {
        (self.on_change)(&self.state());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    use tungstenite::Message;

    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<Option<Session>>>);

    impl Vault for Fake {
        fn load(&self) -> Option<Session> {
            lock(&self.0).clone()
        }
        fn save(&self, session: &Session) -> Result<(), String> {
            *lock(&self.0) = Some(session.clone());
            Ok(())
        }
        fn clear(&self) {
            *lock(&self.0) = None;
        }
    }

    /// A small LuckyPlans server: sign-in with "right", and the status stream
    /// for "Bearer good" while `accepts` is true.
    struct Server {
        url: String,
        accepts: Arc<AtomicBool>,
        links: Arc<AtomicUsize>,
    }

    impl Server {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let accepts = Arc::new(AtomicBool::new(true));
            let links = Arc::new(AtomicUsize::new(0));
            let (accepts_too, links_too) = (accepts.clone(), links.clone());
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let (accepts, links) = (accepts_too.clone(), links_too.clone());
                    thread::spawn(move || answer(stream.unwrap(), &accepts, &links));
                }
            });
            Self { url, accepts, links }
        }
    }

    fn answer(mut stream: TcpStream, accepts: &AtomicBool, links: &AtomicUsize) {
        let mut start = [0; 4];
        while stream.peek(&mut start).unwrap() < 4 {}
        if &start == b"POST" {
            let mut request = String::new();
            while !request.contains("}}") {
                let mut part = [0; 4096];
                let length = stream.read(&mut part).unwrap();
                request.push_str(&String::from_utf8_lossy(&part[..length]));
            }
            let body = if request.contains(r#""password":"right""#) {
                json!({ "data": { "signInWithPassword":
                    { "status": "Active", "accessToken": "good", "displayName": "Ada" } } })
            } else if request.contains(r#""password":"pending""#) {
                json!({ "data": { "signInWithPassword":
                    { "status": "Pending", "accessToken": null, "displayName": null } } })
            } else {
                json!({ "errors": [{ "message": "Unauthorized" }], "data": null })
            }
            .to_string();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                .unwrap();
            return;
        }

        #[allow(clippy::result_large_err)]
        let mut socket = tungstenite::accept_hdr(
            stream,
            |_: &tungstenite::handshake::server::Request,
             mut response: tungstenite::handshake::server::Response| {
                response
                    .headers_mut()
                    .insert("Sec-WebSocket-Protocol", "graphql-transport-ws".parse().unwrap());
                Ok(response)
            },
        )
        .unwrap();
        links.fetch_add(1, Ordering::SeqCst);
        let read = |socket: &mut tungstenite::WebSocket<TcpStream>| -> Value {
            serde_json::from_str(socket.read().unwrap().to_text().unwrap()).unwrap()
        };
        let hello = read(&mut socket);
        socket.send(Message::text(json!({ "type": "connection_ack" }).to_string())).unwrap();
        assert_eq!(read(&mut socket)["type"], "subscribe");
        loop {
            let good = hello["payload"]["authorization"] == "Bearer good";
            let payload = if good && accepts.load(Ordering::SeqCst) {
                json!({ "data": { "extensionStatus": { "version": "1.2.3", "runState": "Running" } } })
            } else {
                json!({ "errors": [{ "message": "Unauthorized" }] })
            };
            let next = json!({ "id": "status", "type": "next", "payload": payload });
            if socket.send(Message::text(next.to_string())).is_err() {
                links.fetch_sub(1, Ordering::SeqCst);
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn account(vault: &Fake) -> Arc<Account> {
        Account::new(Box::new(vault.clone()), Box::new(|_| {}))
    }

    /// Up to 20 seconds: Windows takes 2 to report a closed port.
    fn eventually(what: &str, check: impl Fn() -> bool) {
        for _ in 0..800 {
            if check() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("never happened: {what}");
    }

    fn connected() -> Link {
        Link::Connected { version: "1.2.3".into(), run_state: "Running".into() }
    }

    #[test]
    fn signs_in_links_and_signs_out() {
        let (server, vault) = (Server::start(), Fake::default());
        let account = account(&vault);
        account.sign_in(&server.url, " ada@example.com ", "right").unwrap();
        eventually("connected", || account.state().link == connected());
        let state = account.state();
        assert_eq!(state.email.as_deref(), Some("ada@example.com"));
        assert_eq!(state.display_name.as_deref(), Some("Ada"));
        assert!(state.remembered);
        // The window never sees the token.
        assert!(!serde_json::to_string(&state).unwrap().contains("good"));

        account.sign_out();
        assert_eq!(account.state(), AccountState::default());
        assert!(vault.load().is_none());
        eventually("link closed", || server.links.load(Ordering::SeqCst) == 0);
    }

    #[test]
    fn says_why_a_sign_in_failed() {
        let (server, vault) = (Server::start(), Fake::default());
        let account = account(&vault);
        let refused = |password| account.sign_in(&server.url, "ada@example.com", password);
        assert_eq!(refused("wrong"), Err("Wrong email or password.".into()));
        assert!(refused("pending").unwrap_err().contains("waiting for an admin"));
        assert!(refused("").unwrap_err().contains("Enter"));
        let unreachable = account.sign_in("http://127.0.0.1:1", "ada@example.com", "right");
        assert!(unreachable.unwrap_err().contains("could not be reached"));
        assert_eq!(account.state(), AccountState::default());
        assert!(vault.load().is_none());
    }

    #[test]
    fn resumes_only_on_the_same_server() {
        let (server, vault) = (Server::start(), Fake::default());
        account(&vault).sign_in(&server.url, "ada@example.com", "right").unwrap();

        let again = account(&vault);
        again.resume(&server.url);
        eventually("connected", || again.state().link == connected());

        let elsewhere = account(&vault);
        elsewhere.resume("https://other.example.com");
        assert_eq!(elsewhere.state(), AccountState::default());
        assert!(vault.load().is_none());
    }

    #[test]
    fn signs_out_when_the_server_ends_the_sign_in() {
        let (server, vault) = (Server::start(), Fake::default());
        let account = account(&vault);
        account.sign_in(&server.url, "ada@example.com", "right").unwrap();
        eventually("connected", || account.state().link == connected());
        server.accepts.store(false, Ordering::SeqCst);
        eventually("signed out", || account.state().email.is_none());
        assert!(account.state().notice.unwrap().contains("Sign in again"));
        eventually("forgotten", || vault.load().is_none());
    }

    #[test]
    fn keeps_trying_when_the_server_is_away() {
        let vault = Fake::default();
        vault
            .save(&Session {
                server_url: "http://127.0.0.1:1".into(),
                email: "ada@example.com".into(),
                display_name: None,
                access_token: "good".into(),
            })
            .unwrap();
        let account = account(&vault);
        account.resume("http://127.0.0.1:1");
        eventually("waiting longer", || {
            matches!(account.state().link, Link::Waiting { retry_seconds: 2, .. })
        });
        // Being away is no reason to lose the sign-in.
        assert!(account.state().email.is_some() && vault.load().is_some());
        account.sign_out();
    }
}
