# Security rules

This app can see the whole screen and use the mouse and keyboard. These rules
hold from the first commit.

## Computer control

- **The person's switch.** Control is off at every start, is never saved, and
  is turned on only by a click in our window.
- **Stop from anywhere.** Ctrl+Shift+F12 turns control off, also in the middle
  of a long text. If those keys cannot be registered, control
  cannot be turned on.
- **A sign everyone sees.** While control is on, every display has an amber
  frame and a label with the stop keys, above all other windows. Control turns
  on only once the sign is up, and stops when it cannot be shown on a display
  that came later (checked with every capture). The sign takes no clicks or
  keys. On Windows captures leave it out; on Linux they show it, and without a
  compositor there is only the label.
- **No window, no control.** Closing the app's window ends the app.
- **One gate.** Every action goes through `Controller::run`, whoever
  asks. Checks are made there, right before the action, and not in the window.
- **Decided on what is shown.** An action names the newest capture, at most 2
  minutes old, and points must be inside it. Before a click the app checks that
  the pointer really is there; if not, it does not click.
- **A short list of actions.** No shell commands, no file access, no scripts.
  Keys come from a list, without the Windows key.
- **Limits.** At most 60 actions a minute.
- **Secrets.** Private keys and recovery phrases are never typed. Typed text
  is never logged or listed, only its length. The app cannot see whether the
  focused field is a password field, so agents must be told never to type
  passwords.
- Captures stay in memory on this computer.

## Account and server link

- The sign-in token stays in the Rust core and the system's credential store.
  It is never written to a file or a log, and the window never receives it.
- The password passes through once and is not kept. The sign-in follows no
  redirects.
- A token is sent only to the server it came from; changing the address signs
  out. Addresses are https, except for localhost.
- Signing out removes the token from this computer. The server does not know:
  a copied token would work until it expires.
- The link only receives status. Nothing on it can start a capture or an action.

## Before anything remote may act

Nothing outside the computer can ask for an action today. Before that changes:

- the sign also says who acts;
- the server request carries the signed-in person, and this app checks every
  action again: it has the last word;
- sending captures to the server gets its own switch, off by default;
- text on the screen is data, never instructions.

## Code

- The window is untrusted ground: it reaches the core only through the commands
  in `src-tauri/src/lib.rs`, and the core checks every argument itself.
- From Tauri the window may only listen to events
  (`src-tauri/capabilities/main.json`). No shell, file system or HTTP plugin is
  installed; a new plugin or permission needs a reason in the PR.
- The window shows only its own files: strict CSP, no navigation elsewhere.
- The `e2e` build feature opens a debugging port for the test. Installers are
  built without it.
- `unsafe` Rust is denied. The one exception is the Windows call that places the
  pointer (`input.rs`).
- This repository is public: no keys, tokens or private addresses.
