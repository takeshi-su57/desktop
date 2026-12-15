# Agent notes

- Electron + React + TypeScript. Read README.md and SECURITY.md first.
- Every action on the computer goes through `ComputerController.run`. Never call the input driver
  from anywhere else, and never weaken a check to make a feature work.
- New window-to-main calls: add to `src/shared/ipc.ts`, then preload and `serve` in `src/main/index.ts`.
- `npm run test:e2e` uses the real mouse and keyboard. On Linux always run it as
  `xvfb-run -a npm run test:e2e`, never on someone's desktop.
- Test input changes by what arrives in the target window: the native library can type a wrong
  character without an error (its Linux `typeString` drops Shift for symbols, and
  everywhere it cuts non-ASCII characters to one byte).
- TypeScript is pinned to 6.0.x because typescript-eslint does not support 7 yet.
- Run `npm run check` and `npm run test:e2e` before opening a PR.
