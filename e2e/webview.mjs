// Starts the built app and runs JavaScript in its window, the way each
// system's web view allows it: WebDriver on Linux, DevTools on Windows.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { resolve } from 'node:path';
import { chromium } from 'playwright-core';

const APP = resolve(
  process.env.APP ??
    'src-tauri/target/debug/luckyplans-desktop' + (process.platform === 'win32' ? '.exe' : ''),
);

// Up to 3 minutes: the web view's very first start on a fresh Windows takes long.
async function retry(work) {
  for (let i = 0; ; i++) {
    try {
      return await work();
    } catch (err) {
      if (i === 360) throw err;
      await new Promise((done) => setTimeout(done, 500));
    }
  }
}

/** Returns `run(body, ...args)` (an async function body; args as `args`), `screenshot` and `stop`. */
export const openApp = (env = {}) =>
  process.platform === 'win32' ? openWindows(env) : openLinux(env);

async function openWindows(env) {
  const child = spawn(APP, [], { stdio: 'ignore', env: { ...process.env, ...env } });
  child.on('exit', (code) => console.info(`the app ended with code ${code}`));
  let browser;
  const stop = async () => {
    await browser?.close().catch(() => undefined);
    // With its web view processes.
    spawnSync('taskkill', ['/pid', String(child.pid), '/t', '/f']);
  };
  try {
    browser = await retry(() => chromium.connectOverCDP('http://127.0.0.1:9333'));
    const page = await retry(async () => {
      const found = browser.contexts()[0].pages()[0];
      if (!found) throw new Error('the app has no window');
      await found.waitForSelector('h1', { timeout: 1000 });
      return found;
    });
    return {
      run: (body, ...args) =>
        page.evaluate(
          ([code, rest]) => new Function('args', `return (async () => {${code}})()`)(rest),
          [body, args],
        ),
      screenshot: () => page.screenshot(),
      /** Whether the window is on the screen (and not hidden in the tray). */
      visible: async () => {
        const code = `
          Add-Type -Name V -Namespace U -MemberDefinition '
            [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
            [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);'
          [U.V]::IsWindowVisible([U.V]::FindWindow([NullString]::Value, 'LuckyPlans'))`;
        return (
          String(spawnSync('powershell', ['-NoProfile', '-Command', code]).stdout).trim() === 'True'
        );
      },
      /** Starts the app a second time, as the person would; that copy hands over and ends. */
      reopen: () => {
        spawnSync(APP, [], { env: { ...process.env, ...env }, timeout: 30_000 });
      },
      /** Asks the window to close, as its X button does, and says whether the app ended. */
      close: async () => {
        const code = `
          Add-Type -Name W -Namespace U -MemberDefinition '
            [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
            [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);'
          [U.W]::PostMessage([U.W]::FindWindow([NullString]::Value, 'LuckyPlans'), 0x10, 0, 0)`;
        const asked = spawnSync('powershell', ['-NoProfile', '-Command', code]);
        assert.equal(String(asked.stdout).trim(), 'True', String(asked.stderr));
        await new Promise((done) => setTimeout(done, 5000));
        return child.exitCode !== null;
      },
      stop,
    };
  } catch (err) {
    await stop();
    throw err;
  }
}

async function openLinux(env) {
  const base = 'http://127.0.0.1:4445';
  const driver = spawn('WebKitWebDriver', ['--port=4445'], {
    stdio: 'inherit',
    // Its own process group, so stopping it takes the app along.
    detached: true,
    env: { ...process.env, TAURI_WEBVIEW_AUTOMATION: 'true', ...env },
  });
  const ask = async (method, path, body) => {
    const response = await fetch(base + path, {
      method,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const { value } = await response.json();
    if (!response.ok) throw new Error(`${value.error}: ${value.message}`);
    return value;
  };
  await retry(() => ask('GET', '/status'));
  const { sessionId } = await ask('POST', '/session', {
    capabilities: { alwaysMatch: { 'webkitgtk:browserOptions': { binary: APP, args: [] } } },
  });
  const session = `/session/${sessionId}`;
  const run = async (body, ...args) => {
    const result = await ask('POST', `${session}/execute/async`, {
      script: `
        const done = arguments[arguments.length - 1];
        (async (args) => {${body}})(arguments[0]).then(
          (value) => done({ value }), (err) => done({ error: String(err) }));`,
      args: [args],
    });
    if ('error' in result) throw new Error(result.error);
    return result.value;
  };
  await retry(async () => {
    if (!(await run('return Boolean(document.querySelector("h1"))'))) throw new Error('no window');
  });
  return {
    run,
    /** Asks the window to close, as its X button does, and says whether the app ended. */
    close: async () => {
      const closer = resolve('e2e/close-window.py');
      spawnSync('/usr/bin/python3', [closer, 'LuckyPlans'], { stdio: 'inherit' });
      await new Promise((done) => setTimeout(done, 3000));
      return spawnSync('pgrep', ['-f', `^${APP}`]).status === 1;
    },
    /** Whether the window is on the screen (and not hidden in the tray). */
    visible: async () => {
      const closer = resolve('e2e/close-window.py');
      const found = spawnSync('/usr/bin/python3', [closer, 'LuckyPlans', '--visible']);
      return String(found.stdout).trim() === 'true';
    },
    screenshot: async () => Buffer.from(await ask('GET', `${session}/screenshot`), 'base64'),
    stop: async () => {
      await ask('DELETE', session).catch(() => undefined);
      process.kill(-driver.pid);
    },
  };
}
