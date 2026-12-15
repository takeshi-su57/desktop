// Runs the built app on a real screen and lets it use the real mouse and
// keyboard on a second window. On Linux without a screen: xvfb-run -a npm run test:e2e
import assert from 'node:assert/strict';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { _electron } from 'playwright-core';

const TARGET = `data:text/html,${encodeURIComponent(`
  <body style="margin:0;height:5000px">
    <textarea style="position:fixed;left:25vw;top:25vh;width:50vw;height:50vh"></textarea>
  </body>`)}`;

async function eventually(read, expected) {
  let value;
  for (let i = 0; i < 50; i++) {
    value = await read();
    if (value === expected) return;
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  assert.equal(value, expected);
}

for (const scale of [1, 1.5])
  test(`sees and controls the screen at ${scale * 100}% scaling`, { timeout: 90_000 }, (t) =>
    useComputer(t, scale),
  );

async function useComputer(t, scale) {
  const app = await _electron.launch({
    args: [
      '.',
      `--force-device-scale-factor=${scale}`,
      `--user-data-dir=${mkdtempSync(join(tmpdir(), 'luckyplans-e2e-'))}`,
      ...(process.platform === 'linux' ? ['--no-sandbox'] : []),
    ],
  });
  t.after(() => app.close());
  const page = await app.firstWindow();
  await page.getByRole('button', { name: 'Allow control' }).waitFor();
  assert.equal(await page.evaluate(() => typeof window.require), 'undefined');

  // A window of ours over the whole screen, so nothing else is clicked.
  await app.evaluate(async ({ BrowserWindow, screen }, url) => {
    const target = new BrowserWindow({
      ...screen.getPrimaryDisplay().bounds,
      frame: false,
      alwaysOnTop: true,
    });
    globalThis.target = target;
    await target.loadURL(url);
    target.focus();
  }, TARGET);
  const inTarget = (code) =>
    app.evaluate((_electron, js) => globalThis.target.webContents.executeJavaScript(js), code);

  const call = (method, ...args) =>
    page.evaluate(([name, rest]) => window.desktop[name](...rest), [method, args]);
  const displays = (await call('listDisplays')).value;
  const shot = await call('capture', displays.find((d) => d.primary).id);
  assert.ok(shot.ok, shot.error);
  const { id: captureId, width, height, image } = shot.value;
  assert.ok(image.length > 1000);

  const middle = { captureId, x: Math.floor(width / 2), y: Math.floor(height / 2) };
  const act = async (action) => {
    const result = await call('runAction', action);
    assert.ok(result.ok, result.error);
  };

  const refused = await call('runAction', { type: 'click', ...middle });
  assert.equal(refused.error, 'Computer control is off.');

  assert.ok((await call('setControlAllowed', true)).ok);
  await act({ type: 'click', ...middle });
  await eventually(() => inTarget('document.activeElement.tagName'), 'TEXTAREA');
  // The pointer lands where the capture said it would (2 px for rounding).
  // The window can be smaller than the screen (the Windows taskbar), so compare on the screen.
  const [size, origin] = await app.evaluate(({ screen }) => [
    screen.getPrimaryDisplay().size,
    globalThis.target.getContentBounds(),
  ]);
  await inTarget('addEventListener("mousemove", (e) => (window.at = [e.clientX, e.clientY])); 0');
  for (const [fx, fy] of [
    [0.25, 0.125],
    [0.9, 0.9],
    [0.02, 0.5],
  ]) {
    await inTarget('window.at = null');
    await act({
      type: 'move',
      captureId,
      x: Math.floor(width * fx),
      y: Math.floor(height * fy),
    });
    await eventually(() => inTarget('Boolean(window.at)'), true);
    await new Promise((resolve) => setTimeout(resolve, 200));
    const [clientX, clientY] = await inTarget('window.at');
    const [x, y] = [origin.x + clientX, origin.y + clientY];
    assert.ok(
      Math.abs(x - size.width * fx) <= 2 && Math.abs(y - size.height * fy) <= 2,
      `pointer at ${x}, ${y}, expected ${size.width * fx}, ${size.height * fy}; ` +
        JSON.stringify({ size, capture: { width, height } }),
    );
  }
  const value = () => inTarget('document.querySelector("textarea").value');
  // Every printable character, so a wrong one never goes unnoticed.
  const ascii = String.fromCharCode(...Array.from({ length: 95 }, (_, i) => 32 + i));
  const text = `Hello, World!\n${ascii}`;
  await act({ type: 'type', captureId, text });
  await eventually(value, text);
  // What cannot be typed right is refused whole, not typed wrong.
  assert.equal((await call('runAction', { type: 'type', captureId, text: 'caf\u00e9' })).ok, false);
  assert.equal(await value(), text);
  await act({ type: 'press', captureId, keys: 'ctrl+a' });
  await act({ type: 'press', captureId, keys: 'backspace' });
  await eventually(value, '');

  // Well inside the window: its outer pixels are the resize edge.
  const beside = { x: Math.floor(width / 10), y: Math.floor(height / 10) };
  await act({ type: 'scroll', captureId, ...beside, direction: 'down', amount: 3 });
  await eventually(() => inTarget('scrollY > 50'), true);

  // The stop keys, pressed on the real keyboard path, turn control off.
  await act({ type: 'press', captureId, keys: 'ctrl+shift+f12' });
  await eventually(async () => (await call('getControl')).value.allowed, false);
  assert.equal((await call('runAction', { type: 'click', ...middle })).ok, false);
}
