# Agent notes

- Tauri 2: the core is Rust (`src-tauri/`), the window React + TypeScript (`src/`). No Electron: the
  owner wants the app light, so weigh every new dependency. Read README.md and SECURITY.md first.
- Every action on the computer goes through `Controller::run`, or `run_for` for the agent.
  Never call the input driver from anywhere else, and never weaken a check to make a feature work.
- The agent's actions are described to the model in the server's repository
  (`scripts/research-session/lib/desktop.mjs`). A new action goes into the
  app first: an app must not get an answer it does not know.
- New window-to-core calls: a command in `src-tauri/src/lib.rs`, its types in `src/api.ts`. Commands
  that wait or take long are `#[tauri::command(async)]`, or they freeze the window.
- No Rust on the machine? `scripts/linux.sh <command>` runs anything in a container with a virtual
  screen. `npm run test:e2e` uses the real mouse and keyboard: never run it on someone's desktop.
- Test input changes by what arrives in the target program: input libraries drop or change characters
  without an error (see `BORROWED_KEY_PAUSE`), and enigo's absolute move on Windows knows only the
  main display (see `set_pointer`). These are timing bugs, so repeat the test.
- TypeScript is pinned to 6.0.x because typescript-eslint does not support 7 yet.
- Run `npm run check`, `npm run build:e2e` and `npm run test:e2e` before opening a PR.
