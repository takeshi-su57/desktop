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
- show whether the LuckyPlans server answers.

No agent drives it yet and nothing is sent to the server: captures stay on the
computer, and you try the actions by hand in the window.

Works on Windows and on Linux with X11 (not Wayland). Typing is limited to plain
English letters, digits and symbols for now. Built with Electron,
React 19, TypeScript and Tailwind CSS 4.

## Getting started

Needs Node 24 or later (`.nvmrc` pins 26).

```bash
npm install
npm run dev
```

Press **Capture**, then **Allow control**, and click on the capture: the app
clicks that place on the real screen.

## Scripts

| Script                  | What it does                                                      |
| ----------------------- | ----------------------------------------------------------------- |
| `npm run dev`           | Run the app with hot reload                                       |
| `npm run check`         | Typecheck, lint, format check and unit tests                      |
| `npm run test:e2e`      | Build, then use the real mouse and keyboard on a test window      |
| `npm run dist`          | Installer for this system into `release/` (`.exe` or `.AppImage`) |
| `npm run test:packaged` | Check the packaged app starts and can control the computer        |

`test:e2e` takes over the mouse and keyboard for a few seconds. On Linux, run
it on a virtual screen: `xvfb-run -a npm run test:e2e`.

## Layout

```
src/
  shared/
    actions.ts      the actions, their checks and wording
    ipc.ts          everything the window may ask the main process
  main/
    index.ts        window, stop keys, wiring
    computer/
      controller.ts the gate every action passes (see SECURITY.md)
      screen.ts     eyes: displays, captures, capture pixel -> screen pixel
      input.ts      hands: the only file that uses the native input library
    settings.ts     server address, in one JSON file
    ping.ts         server reachability check
  preload/          the typed bridge between the two
  renderer/         the window (React)
e2e/                tests on a real screen
```

## How an action works

1. `capture(displayId)` returns a JPEG (longest side at most 1568 px) and an id.
2. `runAction({ type: 'click', captureId, x, y })` names that capture, and a
   point in **its** pixels. The caller never deals with display positions or
   scaling.
3. The controller checks the switch, the capture, the limits and the action,
   then moves the real mouse.

A new action is added in `src/shared/actions.ts` first, then in
`controller.ts`, with a case in both test suites.

## Configuration

Copy `.env.example` to `.env` to change the default server address of a build.
It can also be changed in the app.

## Installers

CI builds and tests a Windows installer and a Linux AppImage on every push;
they are on the run's page under Artifacts. They are not code-signed yet, so
Windows SmartScreen warns at the first start.
