# LuckyPlans desktop

The LuckyPlans platform on the desktop, for computer use: it sees the screen
and uses the mouse and keyboard. The
[Chrome extension](https://github.com/takeshi-su57/chrome-extension) does the
same inside web pages; this app is for everything outside the browser.

Today it can:

- capture any display,
- click, double-click, right-click, move, scroll, type and press keys on it,
  only while **Allow control** is on (off at every start;
  <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>F12</kbd> stops it from anywhere),
- show a sign on every display while control is on: an amber frame and a label
  with the stop keys,
- work on a task: the **agent** looks at the screen, decides the next clicks and keys,
  and goes on until it is done or needs you,
- sign in with a LuckyPlans account and keep a live link to the server while
  signed in: it reconnects by itself, and shows the server's version.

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
    sign.rs           the "control is on" sign; its page is sign.html
    actions.rs        the actions, their checks and wording
    screen.rs         eyes: displays, captures, capture pixel -> screen pixel
    input.rs          hands: the only file that uses the input library
    server.rs         server address and reachability
    account.rs        who is signed in, the saved session, keeping the link open
    api.rs            sign-in, the agent's questions and the link (GraphQL)
  capabilities/       what Tauri itself lets the window do
  tauri.conf.json     app, security and installer settings
src/                  the window (React); api.ts has every call to the core
e2e/                  tests on a real screen, and of signing in
```

## How an action works

1. `capture` returns a JPEG (longest side at most 1568 px) and an id.
2. `run_action` with `{ type: 'click', captureId, x, y }` names that capture,
   and a point in **its** pixels. The caller never deals with display positions
   or scaling.
3. The controller checks the switch, the capture, the limits and the action,
   moves the pointer, checks that it arrived, and only then clicks.

A new action is added in `actions.rs` first, then in `controller.rs` and
`src/api.ts`, with a case in the Rust tests and in `e2e/`.

## How the agent works

1. You write a task, tick the box that lets captures go to the server, and press
   **Start**. The window hides, and the sign says that the agent is at work.
2. Every step, the app captures the display and sends it with the task and the result
   of the last actions (`askRoleChat`, kind `desktop`). It reads `roleChat` every
   second until the answer is there.
3. The answer is one JSON object: up to 5 actions, or `done`, or `ask`. The app checks
   that the screen still looks the same, and runs the actions through the controller.
4. On `done`, `ask`, a stop or a problem, control goes off and the window comes back.
   You can answer in the same conversation, or start a new task.

Its prompt, model and limits are in the server's repository (`docs/desktop-agent.md`).
The server and its research nodes need the release that has the desktop agent; until
then the app says so. `e2e/agent.test.mjs` runs all of it with a stand-in for the model.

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

## Installers

CI builds and tests the Windows installer and a Linux `.deb` on every push;
they are on the run's page under Artifacts. They are not code-signed yet, so
Windows SmartScreen warns at the first start.
