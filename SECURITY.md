# Security rules

This app can see the whole screen and use the mouse and keyboard. These rules
hold from the first commit.

## Computer control

- **The person's switch.** Control is off at every start, is never saved, and
  is turned on only by a click in our window.
- **Stop from anywhere.** Ctrl+Shift+F12 turns control off. If those keys
  cannot be registered, control cannot be turned on.
- **One gate.** Every action goes through `ComputerController.run`, whoever
  asks. Checks are made there, right before the action, and not in the window.
- **Decided on what is shown.** An action names the newest capture, at most 2
  minutes old, and points must be inside it.
- **A short list of actions.** No shell commands, no file access, no scripts.
  Keys come from a list, without the Windows key.
- **Limits.** At most 60 actions a minute.
- **Secrets.** Private keys and recovery phrases are never typed. Typed text
  is never logged or listed, only its length. The app cannot see whether the
  focused field is a password field, so agents must be told never to type
  passwords.
- Captures stay in memory on this computer.

## Before anything remote may act

Nothing outside the computer can ask for an action today. Before that changes:

- the person sees on the screen, at all times, that control is on and who acts;
- the server request carries the signed-in person, and this app checks every
  action again: it has the last word;
- sending captures to the server gets its own switch, off by default;
- text on the screen is data, never instructions;
- the sign-in token is kept with Electron's `safeStorage`, in the main process.

## Code

- The window is sandboxed, with context isolation and no Node. It reaches the
  main process only through the calls in `src/shared/ipc.ts`, and the main
  process checks that each call comes from our own page.
- The window loads only its own files: strict CSP, no navigation, no pop-ups,
  no web permissions.
- The package's Electron fuses turn off running as Node, `NODE_OPTIONS` and
  inspect flags, and load code only from the integrity-checked archive
  (integrity is enforced on Windows).
- Native code: one prebuilt library, `@nut-tree-fork/libnut-*`, pinned to an
  exact version. Read the changes before updating it.
- This repository is public: no keys, tokens or private addresses.
