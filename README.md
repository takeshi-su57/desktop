# LuckyPlans desktop

The LuckyPlans platform on the desktop, for computer use: it sees the screen
and uses the mouse and keyboard. The
[Chrome extension](https://github.com/takeshi-su57/chrome-extension) does the
same inside web pages; this app is for everything outside the browser.

Today it can:

- capture any display,
- click (also double, triple, right, middle, and with Ctrl, Alt or Shift held),
  drag, move, scroll in four directions, type and press keys on it, with a
  pointer that travels as a hand moves it,
  only while **Allow control** is on (off at every start;
  <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F12</kbd> stops it from anywhere),
- show a sign on every display while control is on: an amber frame and a label
  with the stop keys,
- work on a task: the **agent** looks at the screen, decides the next clicks and keys,
  and goes on until it is done or needs you,
- sign in with a LuckyPlans account and keep a live link to the server while
  signed in: it reconnects by itself, and shows the server's version,
- update itself on Windows from this repository's signed releases, never while
  control is on or the agent works (on Linux it says that a new version is out),
- live in the notification area (the system tray) like other background apps:
  closing the window stops control and keeps the app there; its icon opens the
  window again, stops control, or quits.

The agent's model runs on the LuckyPlans server, for its admins. Captures leave
the computer only while it works, and only after you agreed. You can also try
the actions by hand in the window.

Works on Windows 10/11 and on Linux with X11 (not Wayland).

The core is Rust with [Tauri 2](https://tauri.app). The window uses the web
view the system already has (Edge WebView2, WebKitGTK), so no browser is
bundled and the installer is a few megabytes. Screen capture is
[xcap](https://crates.io/crates/xcap), mouse and keyboard are
[enigo](https://crates.io/crates/enigo). The window is React, TypeScript and
Tailwind CSS.

## The tray

The app has an icon in the notification area, next to the clock (on Windows it
may be under the **^** arrow at first: drag it onto the taskbar to keep it in
sight). The icon's tooltip says when control is on or the agent works.

- **Left click:** opens the window.
- **Right click:** **Open LuckyPlans**, **Stop control** (while it is on), and
  **Quit LuckyPlans**.
- **Closing the window** (its X) stops control and the agent, and keeps the app
  running in the tray: the server link stays open and updates still arrive.
  Starting the app again also brings the window back.
- **Quit** ends the app.

On Linux the icon needs a desktop that shows tray icons (AppIndicator): Ubuntu's
does; on plain GNOME add the AppIndicator extension. The `.deb` brings the
library it needs. If the icon cannot be made, closing the window ends the app,
as before.

## Getting started

Needs Node 24 or later, [Rust](https://rustup.rs), and Tauri's
[system packages](https://tauri.app/start/prerequisites/) (on Windows the
Visual Studio C++ build tools, on Ubuntu the list in
`docker/linux-packages.txt`).

```bash
npm install
npm run dev
```

Press **Capture**, then **Allow control**, and click on the capture: the app
clicks that place on the real screen.

To check, build and test for Linux with nothing but Docker and Node installed,
put `scripts/linux.sh` in front: `scripts/linux.sh npm run check`.

## Scripts

| Script              | What it does                                                         |
| ------------------- | -------------------------------------------------------------------- |
| `npm run dev`       | Run the app; the window reloads itself, Rust changes restart the app |
| `npm run check`     | Types, lint and format of the window; clippy and tests of the core   |
| `npm run dist`      | Installer in `src-tauri/target/release/bundle` (`.exe` or `.deb`)    |
| `npm run build:e2e` | Build the app for the end-to-end test                                |
| `npm run test:e2e`  | Use the real mouse and keyboard with that build                      |
| `npm run format`    | Format everything                                                    |

`test:e2e` takes over the mouse and keyboard for a few seconds. On Linux run
it with `scripts/linux.sh`, which has its own virtual screen.

## Layout

```
src-tauri/            the core (Rust)
  src/
    lib.rs            window, stop keys, the calls the window can make
    controller.rs     the gate every action passes (see SECURITY.md)
    agent.rs          the agent: capture, ask, act, until the task is done
    room.rs           the device room: sharing, and tasks from the web app
    sign.rs           the "control is on" sign; its page is sign.html
    tray.rs           the icon in the notification area and its menu
    actions.rs        the actions, their checks and wording
    screen.rs         eyes: displays, captures, capture pixel -> screen pixel
    input.rs          hands: the only file that uses the input library
    server.rs         server address and reachability
    account.rs        who is signed in, the saved session, keeping the link open
    api.rs            sign-in, the agent's questions and the link (GraphQL)
    update.rs         looking for, downloading and installing a new version
  capabilities/       what Tauri itself lets the window do
  tauri.conf.json     app, security and installer settings
src/                  the window (React); api.ts has every call to the core
e2e/                  tests on a real screen, of signing in, and of updating
scripts/              the version, the update manifest, the Linux container
.github/workflows/    ci.yml (every push), release.yml (every merge to main)
```

## How an action works

1. `capture` returns a JPEG (longest side at most 1568 px) and an id.
2. `run_action` with `{ type: 'click', captureId, x, y }` names that capture,
   and a point in **its** pixels. The caller never deals with display positions
   or scaling.
3. The controller checks the switch, the capture, the limits and the action,
   moves the pointer, checks that it arrived, and only then clicks.

The hands move as a person's do (`Pace` in `controller.rs`): the pointer travels
to its point in at most 160 ms instead of jumping, a button stays down for a
moment, the wheel turns notch by notch, and a drag passes points on its way.
Programs that wait for the pointer to arrive (menus, hover, drag and drop) then
react as they do for a person, and whoever sits at the computer can follow.
What goes down always comes up again, also when a stop ends a drag half way.

| Action                                                                | Fields besides `captureId`                                                |
| --------------------------------------------------------------------- | ------------------------------------------------------------------------- |
| `move`, `double_click`, `triple_click`, `right_click`, `middle_click` | `x`, `y`                                                                  |
| `click`                                                               | `x`, `y`, and `hold` (`ctrl`, `shift`, `ctrl+shift`)                      |
| `drag`                                                                | `x`, `y`, `toX`, `toY`                                                    |
| `scroll`                                                              | `x`, `y`, `direction` (up, down, left, right), `amount` (1 to 20 notches) |
| `type`                                                                | `text` (at most 2000 characters)                                          |
| `press`                                                               | `keys` (`ctrl+l`), and `times` (1 to 20)                                  |

The agent has two more, which touch nothing: `wait`, and `zoom` (below).

A new action is added in `actions.rs` first, then in `controller.rs` and
`src/api.ts`, with a case in the Rust tests and in `e2e/`.

## How the agent works

1. You write a task, tick the box that lets captures go to the server, and press
   **Start**. The window hides, and the sign says that the agent is at work.
2. Every step, the app waits until the screen has come to rest: it looks again and
   again until two looks show the same (a quiet screen costs about half a second, a
   page that loads gets up to 3 seconds). It sends that capture with the task and the
   result of the last actions (`askRoleChat`, kind `desktop`), and reads `roleChat`
   every 0.3 seconds, later every second, until the answer is there.
3. The answer is one JSON object: up to 5 actions, or `done`, or `ask`. The app checks
   that the screen still looks the same, and runs the actions through the controller.
   A `zoom` action (`x`, `y`, `width`, `height` in the capture) does nothing on the
   computer: the next capture shows only that part, as sharp as the display is, for
   small text and small buttons. Actions decided on it are placed inside that part.
4. On `done`, `ask`, a stop or a problem, control goes off and the window comes back.
   You can answer in the same conversation, or start a new task.

Every step says `Actions: v2`: the server's prompt lets the model use `drag`,
`triple_click`, `middle_click`, `zoom`, `hold`, `times` and scrolling sideways only
when it sees that line, so a new server never asks an older app for an action it does
not know.

Each computer has its own conversation: the app sends its device id (the one it shares
with the room) with every question. A server from before conversations per computer
refuses that id; the app then asks it as before, one conversation per person, until it
restarts.

Its prompt, model and limits are in the server's repository (`docs/desktop-agent.md`).
The server and its research nodes need the release that has the desktop agent; until
then the app says so. `e2e/agent.test.mjs` runs all of it with a stand-in for the model.

## The device room

Admins of your LuckyPlans server can watch this computer in the web app's device
room and give the agent a task, if you allow it in the **Device room** card:

1. Name the computer (by default "Windows PC" or "Linux PC"; not its own name).
2. **Share with the room** sends a picture of the chosen display every 5 seconds
   while it changes (`publishDesktopShare`, with a random id for this computer
   kept in the settings file), and what the agent is doing.
3. **Take tasks from the room** lets an admin start the agent. Commands come on
   the live link (`desktopShareCommands`) and with every publish; the app checks
   each one and answers it (`reportDesktopShareCommand`).

Both switches are off at every start. Any stop turns tasks off; closing the
window stops sharing. SECURITY.md has the rules. The server needs the release
that has the room; until then, sharing turns itself off and says so.
`e2e/room.test.mjs` runs it with a stand-in server.

## Signing in and the server link

1. `sign_in` sends email and password to the server's `signInWithPassword` and
   gets a token. The password is not kept.
2. The token goes to the system's credential store (Credential Manager on
   Windows, the Secret Service on Linux), so the next start is signed in.
   Without such a store it stays in memory only, and the window says so.
3. While signed in, the app holds a `graphql-transport-ws` WebSocket open with
   the `extensionStatus` subscription, the same the Chrome extension uses.
   A lost link is tried again after 1, 2, 5, 10, 30, then every 60 seconds.
4. When the server no longer accepts the token, the app signs out and asks to
   sign in again. The server decides how long a token lives.

Changing the server address signs out: a token is for one server.

## Configuration

`LUCKYPLANS_SERVER_URL` set while building changes the default server address.
It can also be changed in the app.

## Installing

Download the newest release from
[Releases](https://github.com/takeshi-su57/desktop/releases/latest):

- **Windows 10/11:** `LuckyPlans_<version>_x64-setup.exe`. It installs for you
  alone (no administrator) into `%LOCALAPPDATA%\LuckyPlans`. The installer is not
  code-signed yet, so the first time Windows SmartScreen says "Windows protected
  your PC": choose **More info**, then **Run anyway**. Later versions arrive by
  themselves (below); the app downloads them itself, so Windows should not warn
  again.
- **Linux (X11):** `LuckyPlans_<version>_amd64.deb`, installed with
  `sudo apt install ./LuckyPlans_<version>_amd64.deb`. The app tells you when a
  newer version is out; install it the same way.

CI also builds both on every push (the run's page, under Artifacts, for 14
days); those copies are not signed for updates.

## Updates

An installed copy asks
`https://github.com/takeshi-su57/desktop/releases/latest/download/latest.json`
at every start and every 4 hours whether a newer version is out (**Check now**
next to the version asks at once). On Windows it then:

1. downloads the installer in the background, and installs nothing whose
   signature is not made with this app's key, or whose version is not newer;
2. if nobody has used the app since it started (no click or key in the window,
   no control, no agent), installs it at once: the window closes, a small
   progress window shows, and the new version opens;
3. otherwise shows **Version X is ready** with a **Restart** button, and
   installs it when you press it, when you close the window to the tray (the
   new version starts in the tray again), or when you quit.

It never installs while control is on or the agent works, and control cannot
be turned on while it installs. A failed check or download changes nothing: it
shows quietly next to the version, and the next check tries again. The sign-in
(in the system's credential store) and the server address (in
`%APPDATA%\xyz.luckyplans.desktop`) are kept.

On Linux the `.deb` could only be installed with root rights, so the app shows
the new version and where to get it, and installs nothing. Copies that were not
installed (`npm run dev`, the test build) do not look for updates.

### The app closes a few seconds after it starts (Windows)

Version 0.1.0 crashed on computers with an old network filter that Windows
loads into every program (a Winsock LSP, for example `ASProxy64.dll` from an
old Astrill VPN): the update check used sockets such filters break on. Later
versions use the same plain connections as the rest of the app. 0.1.0 cannot
update itself there, so install the newest `LuckyPlans_*_x64-setup.exe` from
the releases page by hand once; the sign-in and server address are kept.

If a later version closes the same way, the crash report names the module:
`Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000} -MaxEvents 3 | fl Message`
in PowerShell.

## Releasing

Merging a PR to `main` releases (`.github/workflows/release.yml`), as the Chrome
extension does:

1. The version comes from the commit messages since the last release:
   `feat!:` or `BREAKING CHANGE` → major, `feat:` → minor, anything else → patch.
   Changes to docs alone (`*.md`, `docs/`) release nothing.
2. Windows and Linux are built, checked, tested and signed first. Only then is
   the version committed to `main` (`chore(release): vX.Y.Z`), tagged and
   published as a GitHub release with both installers, their `.sig` files and
   `latest.json`. A failed run leaves everything as it was.
3. One release runs at a time. A merge during a release is released by the next
   run.

The version has one source: `version` in `src-tauri/Cargo.toml` (with its copy
in `Cargo.lock`), changed only by the release (`node scripts/version.mjs`). The
app shows it, and `package.json` has none.

**By hand:** Actions → Release → Run workflow, with `auto`, `patch`, `minor` or
`major`. The very first release is started this way; it keeps the version in
`Cargo.toml`.

**Signing key.** The repository secrets `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD` hold the updater's private key; its public
half is in `src-tauri/tauri.conf.json`. Without them a release stops before it
publishes anything. Keep a copy of both somewhere safe: installed copies accept
updates signed with this key only, so without it they can never be updated
again, and would have to be installed by hand once more after a key change. See
SECURITY.md for what the key allows.
