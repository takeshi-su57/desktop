//! Updates: the app looks for a newer release of itself, downloads it in the
//! background and installs it only while nobody uses the computer through it.
//! Only a release signed with our key and newer than the running version is
//! ever installed. See SECURITY.md.

use crate::controller::Controller;
use serde::Serialize;
use std::{
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Runtime};
use tauri_plugin_updater::UpdaterExt;

/// Between two checks.
const EVERY: Duration = Duration::from_secs(4 * 60 * 60);
/// "Check now" does nothing if the last check is younger than this.
const MIN_GAP: Duration = Duration::from_secs(20);
/// How long the agent gets to end when the app is closed with an update ready.
const AGENT_GRACE: Duration = Duration::from_secs(3);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

pub const RELEASES_PAGE: &str = "https://github.com/takeshi-su57/desktop/releases";

/// Where releases come from: GitHub, or a stand-in in tests.
pub trait Releases: Send + Sync {
    /// The newest release if it is newer than this app; never an older one.
    fn check(&self) -> Result<Option<Box<dyn Release>>, String>;
}

pub trait Release: Send + Sync {
    fn version(&self) -> String;
    /// The installer, after its signature was checked.
    fn download(&self) -> Result<Vec<u8>, String>;
    /// Checks the signature again and starts the installer. On Windows the app
    /// ends here; with `restart` the new version starts afterwards.
    fn install(&self, package: &[u8], restart: bool) -> Result<(), String>;
}

/// What this copy does about updates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Installed with the Windows installer: downloads and installs.
    Install,
    /// Installed some other way (the Linux .deb): only tells that a new version is out.
    Tell,
    /// Not installed (a development or test build): does not look.
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "state")]
pub enum Phase {
    /// Not checked yet, or nothing newer was found.
    Idle,
    Checking,
    Downloading {
        version: String,
    },
    /// Downloaded and checked: installs when the app starts again.
    Ready {
        version: String,
    },
    /// Newer, but this copy cannot install it itself.
    Available {
        version: String,
    },
    Installing {
        version: String,
    },
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// The running version.
    pub current: String,
    pub mode: Mode,
    pub phase: Phase,
    /// Why the last check, download or install failed. Nothing else changes:
    /// the next check tries again.
    pub error: Option<String>,
    /// When the last check ended, in milliseconds since 1970.
    pub checked_at: Option<u64>,
    pub releases_page: &'static str,
}

type OnChange = Box<dyn Fn(&UpdateState) + Send + Sync>;
type IsRunning = Box<dyn Fn() -> bool + Send + Sync>;
/// Told `true` right before an update restarts the app from the tray (so the
/// new version starts there too), and `false` if that install failed.
type TrayRestart = Box<dyn Fn(bool) + Send + Sync>;
/// A release and its checked installer.
type Downloaded = (Arc<dyn Release>, Arc<Vec<u8>>);

struct Inner {
    phase: Phase,
    error: Option<String>,
    checked_at: Option<u64>,
    last_check: Option<Instant>,
    /// The checked installer, kept in memory until it is installed.
    ready: Option<Downloaded>,
}

pub struct Updater {
    current: String,
    mode: Mode,
    releases: Box<dyn Releases>,
    controller: Arc<Controller>,
    agent_running: IsRunning,
    inner: Mutex<Inner>,
    /// Someone did something in the app since it started.
    used: AtomicBool,
    /// The window is closed and the app waits in the tray: nobody uses it.
    in_tray: AtomicBool,
    tray_restart: OnceLock<TrayRestart>,
    on_change: OnChange,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or_default()
}

impl Updater {
    pub fn new(
        current: String,
        mode: Mode,
        releases: Box<dyn Releases>,
        controller: Arc<Controller>,
        agent_running: IsRunning,
        on_change: OnChange,
    ) -> Arc<Self> {
        Arc::new(Self {
            current,
            mode,
            releases,
            controller,
            agent_running,
            inner: Mutex::new(Inner {
                phase: Phase::Idle,
                error: None,
                checked_at: None,
                last_check: None,
                ready: None,
            }),
            used: AtomicBool::new(false),
            in_tray: AtomicBool::new(false),
            tray_restart: OnceLock::new(),
            on_change,
        })
    }

    pub fn state(&self) -> UpdateState {
        let inner = lock(&self.inner);
        UpdateState {
            current: self.current.clone(),
            mode: self.mode,
            phase: inner.phase.clone(),
            error: inner.error.clone(),
            checked_at: inner.checked_at,
            releases_page: RELEASES_PAGE,
        }
    }

    fn change(&self, change: impl FnOnce(&mut Inner)) {
        change(&mut lock(&self.inner));
        (self.on_change)(&self.state());
    }

    /// Someone typed, clicked or used control: from now on the update waits
    /// for a restart or for the app to close, and never closes it by itself.
    pub fn note_use(&self) {
        self.used.store(true, Ordering::SeqCst);
    }

    pub fn on_tray_restart(&self, tell: TrayRestart) {
        let _ = self.tray_restart.set(tell);
    }

    /// The window was closed to the tray (`true`) or opened again. While the
    /// app waits in the tray nobody uses it, so a downloaded update installs
    /// then, and the new version starts in the tray.
    pub fn to_tray(self: &Arc<Self>, in_tray: bool) {
        self.in_tray.store(in_tray, Ordering::SeqCst);
        if in_tray && lock(&self.inner).ready.is_some() {
            let updater = Arc::clone(self);
            thread::spawn(move || updater.install_from_tray());
        }
    }

    fn install_from_tray(&self) {
        // Closing the window stopped the agent: it gets a moment to end.
        let since = Instant::now();
        while (self.agent_running)() && since.elapsed() < AGENT_GRACE {
            thread::sleep(Duration::from_millis(50));
        }
        if !self.in_tray.load(Ordering::SeqCst) {
            return;
        }
        let tell = |restarting| {
            if let Some(tell) = self.tray_restart.get() {
                tell(restarting);
            }
        };
        tell(true);
        if let Err(err) = self.install(true) {
            tell(false);
            eprintln!("The update waits: {err}");
        }
    }

    /// Checks now, at start and then every few hours, on a thread of its own.
    pub fn start(self: &Arc<Self>) {
        if self.mode == Mode::Off {
            return;
        }
        let updater = Arc::clone(self);
        thread::spawn(move || {
            updater.check(true);
            loop {
                thread::sleep(EVERY);
                updater.check(false);
            }
        });
    }

    /// Looks for a newer release and downloads it. A failure is only shown:
    /// what was there before stays. At start, an update found while nobody
    /// uses the app is installed at once, and the app starts again.
    pub fn check(&self, at_start: bool) {
        if self.mode == Mode::Off {
            return;
        }
        let before = {
            let mut inner = lock(&self.inner);
            let busy = matches!(
                inner.phase,
                Phase::Checking | Phase::Downloading { .. } | Phase::Installing { .. }
            );
            let recent = inner.last_check.is_some_and(|at| at.elapsed() < MIN_GAP);
            if busy || (recent && !at_start) {
                return;
            }
            inner.last_check = Some(Instant::now());
            std::mem::replace(&mut inner.phase, Phase::Checking)
        };
        (self.on_change)(&self.state());

        let found = self.releases.check();
        let checked_at = Some(now_ms());
        let release = match found {
            Err(err) => {
                return self.change(|inner| {
                    inner.phase = before;
                    inner.error = Some(format!("The update check failed: {err}"));
                    inner.checked_at = checked_at;
                });
            }
            Ok(None) => {
                return self.change(|inner| {
                    // A downloaded update stays: the release may only have been withdrawn.
                    inner.phase = match before {
                        Phase::Ready { .. } => before,
                        _ => Phase::Idle,
                    };
                    inner.error = None;
                    inner.checked_at = checked_at;
                });
            }
            Ok(Some(release)) => release,
        };
        let version = release.version();
        let known = matches!(&before, Phase::Ready { version: had } if *had == version);
        if known || self.mode == Mode::Tell {
            return self.change(|inner| {
                inner.phase = if known { before } else { Phase::Available { version } };
                inner.error = None;
                inner.checked_at = checked_at;
            });
        }

        self.change(|inner| {
            inner.phase = Phase::Downloading { version: version.clone() };
            inner.checked_at = checked_at;
        });
        match release.download() {
            Err(err) => self.change(|inner| {
                inner.phase = before;
                inner.error = Some(format!("Version {version} could not be downloaded: {err}"));
            }),
            Ok(package) => self.change(|inner| {
                inner.ready = Some((Arc::from(release), Arc::new(package)));
                inner.phase = Phase::Ready { version };
                inner.error = None;
            }),
        }

        let downloaded = lock(&self.inner).ready.is_some();
        if !downloaded {
            return;
        }
        if self.in_tray.load(Ordering::SeqCst) {
            self.install_from_tray();
        } else if at_start
            && !self.used.load(Ordering::SeqCst)
            && let Err(err) = self.install(true)
        {
            eprintln!("The update waits: {err}");
        }
    }

    /// Installs the downloaded update, and on Windows ends the app. Only while
    /// control is off and the agent is not at work, checked right here; once
    /// installing has begun, control cannot be switched on.
    pub fn install(&self, restart: bool) -> Result<(), String> {
        if self.mode != Mode::Install {
            return Err("This copy cannot install updates itself.".to_owned());
        }
        let (release, package) =
            lock(&self.inner).ready.clone().ok_or("No update has been downloaded.")?;
        let version = release.version();
        let hold = self.controller.hold_for_update()?;
        if (self.agent_running)() {
            return Err("The agent is at work: the update waits until it is done.".to_owned());
        }
        self.change(|inner| inner.phase = Phase::Installing { version: version.clone() });
        // On Windows a successful install does not come back: the app ends,
        // with control still held off.
        let result = release.install(&package, restart);
        drop(hold);
        if let Err(err) = &result {
            self.change(|inner| {
                inner.phase = Phase::Ready { version };
                inner.error = Some(format!("The update could not be installed: {err}"));
            });
        }
        result
    }

    /// The app is closing: install a downloaded update without starting the
    /// app again. Control must already be off; the agent gets a moment to end.
    pub fn install_at_exit(&self) {
        if lock(&self.inner).ready.is_none() {
            return;
        }
        let since = Instant::now();
        while (self.agent_running)() && since.elapsed() < AGENT_GRACE {
            thread::sleep(Duration::from_millis(50));
        }
        if let Err(err) = self.install(false) {
            eprintln!("The update waits for the next start: {err}");
        }
    }
}

/// The releases of this repository on GitHub. Tauri's updater plugin checks
/// the signature, refuses older versions and runs the installer; the requests
/// themselves go through ureq, like every other request of the app.
///
/// The plugin's own requests use reqwest on tokio, whose sockets some old
/// network filters loaded into every program (Winsock LSPs, such as a 2015
/// VPN client's) crash on, taking the app down a few seconds after it starts.
/// Plain blocking sockets work with them. So never call the plugin's `check`,
/// `download` or `download_and_install`.
pub struct Published<R: Runtime> {
    app: AppHandle<R>,
    /// The manifest of the latest release.
    endpoint: String,
    /// Installers are downloaded from here only.
    downloads: String,
}

impl<R: Runtime> Published<R> {
    /// The plugin must be registered, with exactly one endpoint configured.
    pub fn new(app: AppHandle<R>) -> Result<Self, String> {
        let config = app.config().plugins.0.get("updater").cloned().unwrap_or_default();
        let endpoint = match config["endpoints"].as_array().map(Vec::as_slice) {
            Some([endpoint]) => endpoint.as_str().unwrap_or_default().to_owned(),
            _ => return Err("The app needs exactly one place to look for updates.".to_owned()),
        };
        // Only the Windows update test serves releases over plain http.
        let insecure = config["dangerousInsecureTransportProtocol"] == true;
        if !endpoint.starts_with("https://") && !insecure {
            return Err(format!("Updates must come over https: {endpoint}"));
        }
        let downloads =
            downloads_of(&endpoint).ok_or_else(|| format!("Not a releases address: {endpoint}"))?;
        Ok(Self { app, endpoint, downloads })
    }
}

/// `https://github.com/o/r/releases/latest/download/latest.json` ->
/// `https://github.com/o/r/releases/download/`.
pub fn downloads_of(endpoint: &str) -> Option<String> {
    let base = &endpoint[..endpoint.find("/releases/latest/download/")?];
    Some(format!("{base}/releases/download/"))
}

/// The largest installer the app downloads.
const MAX_PACKAGE: u64 = 256 * 1024 * 1024;

/// A GET with ureq: plain blocking sockets (see `Published`). GitHub answers
/// release downloads with redirects to its file storage, which are followed.
fn fetch(url: &str, timeout: Duration, limit: u64) -> Result<Vec<u8>, String> {
    let mut response = ureq::get(url)
        .config()
        .timeout_global(Some(timeout))
        .build()
        .call()
        .map_err(|err| err.to_string())?;
    response.body_mut().with_config().limit(limit).read_to_vec().map_err(|err| err.to_string())
}

fn describe(err: tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match err {
        E::Minisign(_)
        | E::Base64(_)
        | E::SignatureUtf8(_)
        | E::SignedVersionMismatch { .. }
        | E::MissingSignedVersion => format!("its signature is not ours ({err})"),
        _ => err.to_string(),
    }
}

impl<R: Runtime> Releases for Published<R> {
    fn check(&self) -> Result<Option<Box<dyn Release>>, String> {
        let updater = self
            .app
            .updater_builder()
            // Never a downgrade, whatever the configuration says.
            .version_comparator(|current, release| release.version > current)
            .build()
            .map_err(describe)?;
        let manifest = fetch(&self.endpoint, CHECK_TIMEOUT, 1024 * 1024)?;
        let manifest: serde_json::Value = serde_json::from_slice(&manifest)
            .map_err(|err| format!("the list of releases is unreadable ({err})"))?;
        // Takes the entry for this system, compares the versions and, whatever
        // the configuration says, requires the signature to name the version.
        let Some(update) = updater.restore_update(manifest).map_err(describe)? else {
            return Ok(None);
        };
        if !update.download_url.as_str().starts_with(&self.downloads) {
            return Err(format!(
                "version {} is not offered from this app's releases ({})",
                update.version, update.download_url
            ));
        }
        Ok(Some(Box::new(Signed(update))))
    }
}

struct Signed(tauri_plugin_updater::Update);

impl Release for Signed {
    fn version(&self) -> String {
        self.0.version.clone()
    }

    fn download(&self) -> Result<Vec<u8>, String> {
        let package = fetch(self.0.download_url.as_str(), DOWNLOAD_TIMEOUT, MAX_PACKAGE)?;
        self.0.verify(&package).map_err(describe)?;
        Ok(package)
    }

    fn install(&self, package: &[u8], restart: bool) -> Result<(), String> {
        // The .deb would need root, and asking for a password is not ours to do.
        if !cfg!(windows) {
            return Err("Install the new version from the releases page.".to_owned());
        }
        // Checks the signature again, then starts the installer and ends the app.
        self.0.clone().restart_after_install(restart).install(package).map_err(describe)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::{
        controller::ControlState,
        input::{InputDriver, MouseButton},
        sign::Sign,
    };
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        sync::atomic::AtomicUsize,
    };

    // A key made for these tests only; its secret half was thrown away after
    // signing the packages below.
    const TEST_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IDMwODI2QzlGMzQ5ODhFMEQKUldRTmpwZzBuMnlDTUl5c0F2S1QrdmN2RVhMcUUzWEs0NEg5ZXVNdWhrUVk3TERQWXUyamt0WWwK";
    const PACKAGE: &str = "LuckyPlans test package\n";
    /// `PACKAGE`, signed for version 9.9.9.
    const SIGNED_999: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRTmpwZzBuMnlDTU1ROE02dXlIVHVuRTdmZ0hmMWs3RXNxbU1NU0RKeTFGRkoxYXBpRHNDT09XdWM4UytZbWZNKy9CUFBMWjJubUtrVnJ1dlIzc0IzUmxYSmxaYVgrbncwPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3Mzg3NTQ1CWZpbGU6cGtnCXZlcnNpb246OS45LjkKOHhOYU5LdS9ZRldWOTZsODlCMmt3ZzE4dmpJOTd3aTlpelpaWTdtSnVaQ0lVUWFaZVJpSzE4emQ4WlFwN2FwQ1Q5TkEwNXpKNWI1aWg0aTQyNmx1QVE9PQo=";
    /// `PACKAGE`, signed for version 9.9.8.
    const SIGNED_998: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRTmpwZzBuMnlDTUtVR2N0TEpNRnVoQVl3TVpjS2JoOUR5ZWVzRFdHUG9xN0ZKUmhKaFVDRVZ1bFNkTEFwUDJ4MnlpNFJTSXdqQlhqbktKL3E3Rm9GT3pjSkJRbE9Qd0FjPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3Mzg3NTQ1CWZpbGU6cGtnOTgJdmVyc2lvbjo5LjkuOApxRTNpYXNWSkUyQ1JDR1VaTU9kSEJrejRQOUduckVWRkdNYXNzRnZEZ0gxL2hTRjZ6R2hXOFNHY25EUkxldkNDOGhvb3ZOc0M1dXd4K0MzdXA4ai9Edz09Cg==";
    /// Another package, signed for version 9.9.9.
    const SIGNED_OTHER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIHRhdXJpIHNlY3JldCBrZXkKUlVRTmpwZzBuMnlDTUNjVWFybkp4VExwUzVZc0E2VCt5MVVOVnJhOGdZczAxY0hyUjNHdFA3TGhaRmlFRkxwa2pnVmFMdU82Nk43TFZha0hhZzM3VXlBeUZmWVFidXh4MlFNPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3Mzg3NTQ2CWZpbGU6b3RoZXIJdmVyc2lvbjo5LjkuOQpROGVQbTFtVjZINTlzWHdOQnZldExRK0NwSXljOHRaTjhPRktnNDEvNFlCbmFyWG5iK0lJaVVMdnNyVmJFZjBnNkVadnh3Vm55SStZWVZmS1FNZS9DZz09Cg==";

    // The stand-ins for the gate tests.

    struct NoInput;

    impl InputDriver for NoInput {
        fn move_to(&mut self, _: i32, _: i32) -> Result<(), String> {
            Ok(())
        }
        fn location(&mut self) -> Result<(i32, i32), String> {
            Ok((0, 0))
        }
        fn pass_by(&mut self, _: i32, _: i32) -> Result<(), String> {
            Ok(())
        }
        fn button(&mut self, _: MouseButton, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn scroll(&mut self, _: i32, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn modifier(&mut self, _: crate::actions::Modifier, _: bool) -> Result<(), String> {
            Ok(())
        }
        fn type_char(&mut self, _: char) -> Result<(), String> {
            Ok(())
        }
        fn press(&mut self, _: &crate::actions::Keys) -> Result<(), String> {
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

    fn controller() -> Arc<Controller> {
        Controller::new(
            Ok(Box::new(NoInput)),
            Arc::new(NoSign),
            "Ctrl+Shift+F12",
            Box::new(|_: &ControlState| {}),
        )
    }

    /// What happened, shared by the stand-in and the test.
    #[derive(Default)]
    struct Log {
        checks: AtomicUsize,
        downloads: AtomicUsize,
        /// The `restart` of every install.
        installs: Mutex<Vec<bool>>,
        /// Whether control could be switched on in the middle of installing.
        allowed_while_installing: Mutex<Vec<bool>>,
    }

    struct Fake {
        log: Arc<Log>,
        offer: Option<&'static str>,
        check_fails: bool,
        download_fails: Arc<AtomicBool>,
        install_fails: bool,
        controller: Arc<Controller>,
    }

    impl Releases for Fake {
        fn check(&self) -> Result<Option<Box<dyn Release>>, String> {
            self.log.checks.fetch_add(1, Ordering::SeqCst);
            if self.check_fails {
                return Err("offline".to_owned());
            }
            Ok(self.offer.map(|version| {
                Box::new(FakeRelease {
                    version,
                    log: Arc::clone(&self.log),
                    download_fails: Arc::clone(&self.download_fails),
                    install_fails: self.install_fails,
                    controller: Arc::clone(&self.controller),
                }) as Box<dyn Release>
            }))
        }
    }

    struct FakeRelease {
        version: &'static str,
        log: Arc<Log>,
        download_fails: Arc<AtomicBool>,
        install_fails: bool,
        controller: Arc<Controller>,
    }

    impl Release for FakeRelease {
        fn version(&self) -> String {
            self.version.to_owned()
        }
        fn download(&self) -> Result<Vec<u8>, String> {
            self.log.downloads.fetch_add(1, Ordering::SeqCst);
            if self.download_fails.load(Ordering::SeqCst) {
                return Err("connection reset".to_owned());
            }
            Ok(b"installer".to_vec())
        }
        fn install(&self, package: &[u8], restart: bool) -> Result<(), String> {
            assert_eq!(package, b"installer");
            let allowed = self.controller.allow().is_ok();
            lock(&self.log.allowed_while_installing).push(allowed);
            if self.install_fails {
                return Err("the installer did not start".to_owned());
            }
            lock(&self.log.installs).push(restart);
            Ok(())
        }
    }

    struct Setup {
        updater: Arc<Updater>,
        log: Arc<Log>,
        controller: Arc<Controller>,
        agent: Arc<AtomicBool>,
        download_fails: Arc<AtomicBool>,
    }

    fn setup(mode: Mode, offer: Option<&'static str>, change: impl FnOnce(&mut Fake)) -> Setup {
        let log = Arc::new(Log::default());
        let controller = controller();
        let agent = Arc::new(AtomicBool::new(false));
        let download_fails = Arc::new(AtomicBool::new(false));
        let mut fake = Fake {
            log: Arc::clone(&log),
            offer,
            check_fails: false,
            download_fails: Arc::clone(&download_fails),
            install_fails: false,
            controller: Arc::clone(&controller),
        };
        change(&mut fake);
        let running = Arc::clone(&agent);
        let updater = Updater::new(
            "1.0.0".to_owned(),
            mode,
            Box::new(fake),
            Arc::clone(&controller),
            Box::new(move || running.load(Ordering::SeqCst)),
            Box::new(|_| {}),
        );
        Setup { updater, log, controller, agent, download_fails }
    }

    fn ready(version: &str) -> Phase {
        Phase::Ready { version: version.to_owned() }
    }

    fn installs(setup: &Setup) -> Vec<bool> {
        lock(&setup.log.installs).clone()
    }

    #[test]
    fn installs_at_start_when_nobody_uses_the_app_and_starts_again() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.updater.check(true);
        assert_eq!(installs(&s), [true]);
        // Control could not be switched on in the middle.
        assert_eq!(*lock(&s.log.allowed_while_installing), [false]);
        assert!(!s.controller.state().allowed);
    }

    #[test]
    fn waits_for_a_restart_or_the_end_once_someone_used_the_app() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.updater.note_use();
        s.updater.check(true);
        assert!(installs(&s).is_empty());
        assert_eq!(s.updater.state().phase, ready("1.1.0"));
        // A later check finds the same version: no second download.
        lock(&s.updater.inner).last_check = None;
        s.updater.check(false);
        assert_eq!(s.log.downloads.load(Ordering::SeqCst), 1);
        s.updater.install_at_exit();
        assert_eq!(installs(&s), [false]);
    }

    /// What the tray was told before and after installing.
    fn tray_marks(setup: &Setup) -> Arc<Mutex<Vec<bool>>> {
        let marks = Arc::new(Mutex::new(Vec::new()));
        let told = Arc::clone(&marks);
        setup.updater.on_tray_restart(Box::new(move |restarting| lock(&told).push(restarting)));
        marks
    }

    fn eventually(what: &str, check: impl Fn() -> bool) {
        for _ in 0..200 {
            if check() {
                return;
            }
            thread::sleep(Duration::from_millis(25));
        }
        panic!("never: {what}");
    }

    #[test]
    fn installs_once_the_window_is_closed_to_the_tray_and_starts_there() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        let marks = tray_marks(&s);
        s.updater.note_use();
        s.updater.check(true);
        assert!(installs(&s).is_empty());
        s.updater.to_tray(true);
        eventually("installed", || installs(&s) == [true]);
        assert_eq!(*lock(&marks), [true]);
        assert_eq!(*lock(&s.log.allowed_while_installing), [false]);
    }

    #[test]
    fn a_check_while_in_the_tray_installs() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        let marks = tray_marks(&s);
        s.updater.note_use();
        s.updater.to_tray(true);
        assert!(installs(&s).is_empty());
        s.updater.check(false);
        assert_eq!(installs(&s), [true]);
        assert_eq!(*lock(&marks), [true]);
    }

    #[test]
    fn opening_the_window_again_in_time_keeps_the_update_waiting() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        let marks = tray_marks(&s);
        s.updater.note_use();
        s.updater.check(false);
        // The agent is still ending when the window goes to the tray.
        s.agent.store(true, Ordering::SeqCst);
        s.updater.to_tray(true);
        s.updater.to_tray(false);
        s.agent.store(false, Ordering::SeqCst);
        thread::sleep(AGENT_GRACE + Duration::from_millis(500));
        assert!(installs(&s).is_empty());
        assert!(lock(&marks).is_empty());
    }

    #[test]
    fn a_failed_install_from_the_tray_is_taken_back() {
        let s = setup(Mode::Install, Some("1.1.0"), |fake| fake.install_fails = true);
        let marks = tray_marks(&s);
        s.updater.to_tray(true);
        s.updater.check(false);
        assert_eq!(*lock(&marks), [true, false]);
        assert_eq!(s.updater.state().phase, ready("1.1.0"));
    }

    #[test]
    fn a_later_check_never_installs_by_itself() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.updater.check(false);
        assert!(installs(&s).is_empty());
        assert_eq!(s.updater.state().phase, ready("1.1.0"));
        s.updater.install(true).unwrap();
        assert_eq!(installs(&s), [true]);
    }

    #[test]
    fn never_installs_while_control_is_on() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.controller.allow().unwrap();
        s.updater.check(true);
        assert!(installs(&s).is_empty());
        assert!(s.updater.install(true).unwrap_err().contains("Control is on"));
        s.updater.install_at_exit();
        assert!(installs(&s).is_empty());
        assert!(s.controller.state().allowed);
        assert_eq!(s.updater.state().phase, ready("1.1.0"));

        s.controller.stop();
        s.updater.install(true).unwrap();
        assert_eq!(installs(&s), [true]);
    }

    #[test]
    fn never_installs_while_the_agent_runs() {
        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.agent.store(true, Ordering::SeqCst);
        s.updater.check(true);
        assert!(s.updater.install(true).unwrap_err().contains("agent"));
        s.updater.install_at_exit();
        assert!(installs(&s).is_empty());
        // Refusing let go of control again.
        s.controller.allow().unwrap();
        s.controller.stop();

        s.agent.store(false, Ordering::SeqCst);
        s.updater.install(false).unwrap();
        assert_eq!(installs(&s), [false]);
    }

    #[test]
    fn a_failed_check_or_download_changes_nothing() {
        let s = setup(Mode::Install, None, |fake| fake.check_fails = true);
        s.updater.check(true);
        let state = s.updater.state();
        assert_eq!(state.phase, Phase::Idle);
        assert!(state.error.unwrap().contains("offline"));
        assert!(state.checked_at.is_some());

        let s = setup(Mode::Install, Some("1.1.0"), |_| {});
        s.download_fails.store(true, Ordering::SeqCst);
        s.updater.check(true);
        let state = s.updater.state();
        assert_eq!(state.phase, Phase::Idle);
        assert!(state.error.unwrap().contains("connection reset"));
        assert!(installs(&s).is_empty());
        assert!(s.updater.install(true).is_err());
        // Control still works, and the next check tries again.
        s.controller.allow().unwrap();
        s.controller.stop();
        s.download_fails.store(false, Ordering::SeqCst);
        s.updater.check(false);
        // "Check now" right after a check waits a moment.
        assert_eq!(s.log.downloads.load(Ordering::SeqCst), 1);
        lock(&s.updater.inner).last_check = None;
        s.updater.check(false);
        assert_eq!(s.updater.state().phase, ready("1.1.0"));
        assert_eq!(s.updater.state().error, None);
    }

    #[test]
    fn a_failed_install_keeps_the_update_and_gives_control_back() {
        let s = setup(Mode::Install, Some("1.1.0"), |fake| fake.install_fails = true);
        s.updater.check(true);
        assert!(installs(&s).is_empty());
        let state = s.updater.state();
        assert_eq!(state.phase, ready("1.1.0"));
        assert!(state.error.unwrap().contains("did not start"));
        s.controller.allow().unwrap();
    }

    #[test]
    fn only_tells_where_it_cannot_install() {
        let s = setup(Mode::Tell, Some("1.1.0"), |_| {});
        s.updater.check(true);
        assert_eq!(s.updater.state().phase, Phase::Available { version: "1.1.0".to_owned() });
        assert_eq!(s.log.downloads.load(Ordering::SeqCst), 0);
        assert!(s.updater.install(true).is_err());
        assert!(installs(&s).is_empty());

        let s = setup(Mode::Off, Some("1.1.0"), |_| {});
        s.updater.check(true);
        assert_eq!(s.log.checks.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn finds_the_download_folder_of_the_releases() {
        assert_eq!(
            downloads_of("https://github.com/o/r/releases/latest/download/latest.json").unwrap(),
            "https://github.com/o/r/releases/download/"
        );
        assert_eq!(downloads_of("https://example.com/latest.json"), None);
    }

    #[test]
    fn the_shipped_configuration_is_safe() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &config["plugins"]["updater"];
        assert_eq!(
            updater["endpoints"],
            serde_json::json!([
                "https://github.com/takeshi-su57/desktop/releases/latest/download/latest.json"
            ])
        );
        assert_eq!(updater["requireSignedVersion"], true);
        assert!(updater["pubkey"].as_str().is_some_and(|key| key.len() > 100));
        for setting in updater.as_object().unwrap().keys() {
            assert!(!setting.starts_with("dangerous") && setting != "allowDowngrades", "{setting}");
        }
        // Signing needs the secret key: only the release workflow turns it on.
        assert_eq!(config["bundle"]["createUpdaterArtifacts"], serde_json::Value::Null);
        // The window may not use the updater itself.
        let window = include_str!("../capabilities/main.json");
        assert!(!window.contains("updater"));
    }

    // The real plugin, against a local server and a test key.

    type Routes = Vec<(String, u16, Vec<u8>)>;

    /// Serves the routes (path, status, body) until the test ends; they are
    /// made with the server's address.
    fn serve(routes: impl FnOnce(&str) -> Routes) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let routes = routes(&base);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() {
                    continue;
                }
                // The rest of the request, up to the empty line.
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|read| read > 2) {
                    line.clear();
                }
                let path = first.split(' ').nth(1).unwrap_or_default();
                let (status, body) = routes
                    .iter()
                    .find(|(route, ..)| route == path)
                    .map_or((404, Vec::new()), |(_, status, body)| (*status, body.clone()));
                // A 302's body is where it points to.
                let (location, body) = if status == 302 {
                    (format!("Location: {}\r\n", String::from_utf8_lossy(&body)), Vec::new())
                } else {
                    (String::new(), body)
                };
                let head = format!(
                    "HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        base
    }

    const MANIFEST_PATH: &str = "/releases/latest/download/latest.json";
    const PACKAGE_PATH: &str = "/releases/download/v9.9.9/package";

    /// A manifest as the release workflow writes it, and the package.
    fn release(
        version: &str,
        url: &str,
        signature: &str,
        package: (u16, &str),
    ) -> impl FnOnce(&str) -> Routes {
        let (version, url, signature) = (version.to_owned(), url.to_owned(), signature.to_owned());
        let (status, body) = (package.0, package.1.as_bytes().to_vec());
        move |base| {
            let url = url.replace("{base}", base);
            let platform = serde_json::json!({ "url": url, "signature": signature });
            let manifest = serde_json::json!({
                "version": version,
                "pub_date": "2026-12-16T00:00:00Z",
                "platforms": { "windows-x86_64": platform, "linux-x86_64": platform },
            });
            vec![
                (MANIFEST_PATH.to_owned(), 200, manifest.to_string().into_bytes()),
                (PACKAGE_PATH.to_owned(), status, body),
            ]
        }
    }

    /// The app at version 0.1.0, with the plugin set up as in tauri.conf.json
    /// but with the test key and a local server.
    fn published(routes: impl FnOnce(&str) -> Routes) -> Published<tauri::test::MockRuntime> {
        let base = serve(routes);
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".to_owned(),
            serde_json::json!({
                "pubkey": TEST_KEY,
                "endpoints": [format!("{base}{MANIFEST_PATH}")],
                "requireSignedVersion": true,
                "dangerousInsecureTransportProtocol": true,
            }),
        );
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        assert_eq!(app.package_info().version.to_string(), "0.1.0");
        Published::new(app.handle().clone()).unwrap()
    }

    const OURS: &str = "{base}/releases/download/v9.9.9/package";

    #[test]
    fn takes_a_newer_release_signed_with_our_key() {
        let releases = published(release("9.9.9", OURS, SIGNED_999, (200, PACKAGE)));
        let found = releases.check().unwrap().unwrap();
        assert_eq!(found.version(), "9.9.9");
        assert_eq!(found.download().unwrap(), PACKAGE.as_bytes());
    }

    #[test]
    fn refuses_a_wrong_signature() {
        // The signature of another package.
        let releases = published(release("9.9.9", OURS, SIGNED_OTHER, (200, PACKAGE)));
        let error = releases.check().unwrap().unwrap().download().unwrap_err();
        assert!(error.contains("signature"), "{error}");
        // Our package, signed for another version than the one announced.
        let releases = published(release("9.9.9", OURS, SIGNED_998, (200, PACKAGE)));
        let error = releases.check().unwrap().unwrap().download().unwrap_err();
        assert!(error.contains("signature"), "{error}");
        // Something else than what was signed.
        let releases = published(release("9.9.9", OURS, SIGNED_999, (200, "Changed\n")));
        let error = releases.check().unwrap().unwrap().download().unwrap_err();
        assert!(error.contains("signature"), "{error}");
    }

    #[test]
    fn refuses_an_older_or_the_same_version() {
        for version in ["0.0.9", "0.1.0"] {
            let releases = published(release(version, OURS, SIGNED_999, (200, PACKAGE)));
            assert!(releases.check().unwrap().is_none(), "{version}");
        }
    }

    #[test]
    fn refuses_a_package_from_elsewhere() {
        let elsewhere = "{base}/elsewhere/package";
        let releases = published(release("9.9.9", elsewhere, SIGNED_999, (200, PACKAGE)));
        let error = releases.check().err().unwrap();
        assert!(error.contains("not offered from this app's releases"), "{error}");
    }

    #[test]
    fn follows_redirects_as_github_answers_downloads() {
        let releases = published(|base| {
            // Each route moves to /storage, and its old place points there.
            let routes = release("9.9.9", OURS, SIGNED_999, (200, PACKAGE))(base);
            let mut moved = Vec::new();
            for (path, status, body) in routes {
                let stored = format!("/storage{path}");
                moved.push((path, 302, format!("{base}{stored}").into_bytes()));
                moved.push((stored, status, body));
            }
            moved
        });
        let found = releases.check().unwrap().unwrap();
        assert_eq!(found.download().unwrap(), PACKAGE.as_bytes());
    }

    #[test]
    fn refuses_to_look_for_updates_over_plain_http() {
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".to_owned(),
            serde_json::json!({
                "pubkey": TEST_KEY,
                "endpoints": ["http://example.com/releases/latest/download/latest.json"],
            }),
        );
        let app = tauri::test::mock_builder().build(context).unwrap();
        let error = Published::new(app.handle().clone()).err().unwrap();
        assert!(error.contains("https"), "{error}");
    }

    #[test]
    fn a_failed_download_is_only_an_error() {
        let releases = published(release("9.9.9", OURS, SIGNED_999, (500, "")));
        assert!(releases.check().unwrap().unwrap().download().is_err());
        let releases = published(|_| Vec::new());
        assert!(releases.check().is_err());
    }
}
