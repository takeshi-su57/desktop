# Agent notes

- Tauri 2: the core is Rust (`src-tauri/`), the window React + TypeScript (`src/`). No Electron: the
  owner wants the app light, so weigh every new dependency. Read README.md and SECURITY.md first.
- Every action on the computer goes through `Controller::run`, or `run_for` for the agent.
  Never call the input driver from anywhere else, and never weaken a check to make a feature work.
- The agent's actions are described to the model in the server's repository
  (`scripts/research-session/lib/desktop.mjs`). A new action goes into the
  app first: an app must not get an answer it does not know.
- Timing of the hands is `Pace` in `controller.rs`, and tests run with none. Whatever presses a
  button or holds a key lets it go on every path, errors and stops included. A new action the
  model may use is announced by the `Actions: vN` line of a step (`KNOWS` in `agent.rs`): raise
  it when the server's prompt must know that the app has the action.
- New window-to-core calls: a command in `src-tauri/src/lib.rs`, its types in `src/api.ts`. Commands
  that wait or take long are `#[tauri::command(async)]`, or they freeze the window.
- No Rust on the machine? `scripts/linux.sh <command>` runs anything in a container with a virtual
  screen. `npm run test:e2e` uses the real mouse and keyboard: never run it on someone's desktop.
- Test input changes by what arrives in the target program: input libraries drop or change characters
  without an error (see `BORROWED_KEY_PAUSE`), and enigo's absolute move on Windows knows only the
  main display (see `set_pointer`). These are timing bugs, so repeat the test.
- Updates (`update.rs`): installs only through `Updater::install`, which takes
  `Controller::hold_for_update` and checks the agent; never call the plugin's install elsewhere,
  and never give the window an `updater:` permission. Release builds never get the `e2e` feature.
- All requests go through ureq (plain blocking sockets). Never call the updater plugin's `check` or
  `download`, nor add reqwest/tokio networking: old network filters loaded into every Windows program
  (Winsock LSPs, e.g. old VPN clients) crash the app on those sockets a few seconds after it starts.
- The version lives only in `src-tauri/Cargo.toml` (and `Cargo.lock`). Never change it by hand: the
  release workflow bumps it from the commit types (`feat!:`, `feat:`, others) of merged PRs.
- `e2e/update-windows.mjs` (CI, Windows) installs and updates the app for the current user: never run
  it on someone's computer either.
- The window's X does not end the app: it stops control and hides the window in the tray
  (`close_to_tray` in `lib.rs`). Nothing may turn control on while it waits in the tray.
- The device room (`room.rs`): its two switches are turned on only by `set_room_sharing` and
  `set_room_tasks` from our window. Every stop of the person goes through `stop()` in `lib.rs`, which
  turns tasks off; never stop control in a way that skips it. A room command starts the agent through
  `Agent::start` only, never an action directly.
- TypeScript is pinned to 6.0.x because typescript-eslint does not support 7 yet.
- Run `npm run check`, `npm run build:e2e` and `npm run test:e2e` before opening a PR.
