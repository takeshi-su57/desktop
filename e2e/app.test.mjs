// Drives the app that `npm run build:e2e` built and lets it use the real mouse and
// keyboard on a browser window that fills the screen. It takes over the mouse
// for a few seconds; on Linux use scripts/linux.sh.
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { test } from 'node:test';
import { chromium } from 'playwright-core';
import { openApp } from './webview.mjs';

const TARGET = `
  <body style="margin:0;height:5000px;width:300vw">
    <textarea spellcheck="false" style="position:fixed;left:25vw;top:25vh;width:50vw;height:50vh"></textarea>
  </body>`;

async function eventually(read, expected) {
  let value;
  for (let i = 0; i < 60; i++) {
    value = await read();
    if (value === expected) return;
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.equal(value, expected);
}

test('sees the screen, and controls it only while allowed', { timeout: 300_000 }, async (t) => {
  const app = await openApp();
  t.after(() => app.stop());

  /** A call to the Rust side, as the window makes it: { value } or { error }. */
  const call = (command, args = {}) =>
    app.run(
      `try { return { value: await window.__TAURI_INTERNALS__.invoke(args[0], args[1]) }; }
       catch (err) { return { error: String(err) }; }`,
      command,
      args,
    );
  const button = (name) =>
    app.run(
      `const found = [...document.querySelectorAll('button')].find((b) => b.textContent === args[0]);
       if (!found || found.disabled) return false; found.click(); return true;`,
      name,
    );

  // The window may ask about updates, but never use the updater plugin itself.
  const plugin = await call('plugin:updater|check');
  assert.ok(plugin.error && plugin.value === undefined, JSON.stringify(plugin));
  // A copy that was not installed does not look for updates.
  assert.equal((await call('get_update')).value.mode, 'off');

  // The window itself works, and its calls are answered.
  await eventually(() => button('Capture'), true);
  await eventually(() => app.run('return Boolean(document.querySelector("main img"))'), true);
  if (process.env.SCREENSHOTS) await new Promise((done) => setTimeout(done, 1000)); // let it paint
  if (process.env.SCREENSHOTS)
    writeFileSync(`${process.env.SCREENSHOTS}/screen.png`, await app.screenshot());

  // Another program over the whole screen, so nothing else is clicked.
  const browser = await chromium.launch({
    headless: false,
    channel: process.platform === 'win32' ? 'msedge' : undefined,
    args: ['--kiosk', '--window-position=0,0', '--window-size=1920,1080'],
    chromiumSandbox: false,
  });
  t.after(() => browser.close());
  const target = await (await browser.newContext({ viewport: null })).newPage();
  await target.setContent(TARGET);
  await target.bringToFront();

  const displays = (await call('list_displays')).value;
  const display = displays.find((d) => d.primary) ?? displays[0];
  const look = async () => {
    const shot = await call('capture', { displayId: display.id });
    assert.ok(shot.value, shot.error);
    assert.ok(shot.value.image.length > 1000);
    // What is on the screen, for when something below fails (CI keeps it).
    const jpeg = Buffer.from(shot.value.image.split(',')[1], 'base64');
    writeFileSync('src-tauri/target/e2e-screen.jpg', jpeg);
    return shot.value;
  };
  let { id: captureId, width, height } = await look();
  const at = (fx, fy) => ({ captureId, x: Math.floor(width * fx), y: Math.floor(height * fy) });
  const act = async (action) => {
    assert.equal((await call('run_action', { action })).error, undefined);
  };
  const refusal = async (action) => (await call('run_action', { action })).error;

  assert.equal(await refusal({ type: 'click', ...at(0.5, 0.5) }), 'Computer control is off.');

  await eventually(() => button('Allow control'), true);
  await eventually(async () => (await call('get_control')).value.allowed, true);

  // The pointer lands where the capture said it would (2 px for rounding).
  const size = await target.evaluate(() => {
    window.at = null;
    addEventListener('mousemove', (e) => {
      window.at = [e.screenX, e.screenY];
      // Where the page begins on the screen: the browser has bars of its own.
      window.shift = [e.screenX - e.clientX, e.screenY - e.clientY];
    });
    return [screen.width, screen.height];
  });
  // A browser's first start can take long: go on once it notices the mouse.
  for (let i = 0; !(await target.evaluate(() => window.at !== null)); i++) {
    assert.ok(i < 20, 'the browser does not notice the mouse; see e2e-screen.jpg');
    await act({ type: 'move', ...at(0.4, i % 2 ? 0.4 : 0.6) });
    await new Promise((done) => setTimeout(done, 1000));
    ({ id: captureId, width, height } = await look());
  }
  for (const [fx, fy] of [
    [0.25, 0.2],
    [0.8, 0.85],
    [0.1, 0.5],
  ]) {
    await target.evaluate(() => (window.at = null));
    await act({ type: 'move', ...at(fx, fy) });
    await eventually(() => target.evaluate(() => window.at !== null), true);
    await new Promise((done) => setTimeout(done, 150));
    const [x, y] = await target.evaluate(() => window.at);
    assert.ok(
      Math.abs(x - size[0] * fx) <= 2 && Math.abs(y - size[1] * fy) <= 2,
      `pointer at ${x}, ${y} for ${fx}, ${fy} of ${size}; capture ${width} x ${height}`,
    );
  }

  await act({ type: 'click', ...at(0.5, 0.5) });
  await eventually(() => target.evaluate(() => document.activeElement.tagName), 'TEXTAREA');
  const value = () => target.evaluate(() => document.querySelector('textarea').value);

  // Every printable character and some beyond, so a wrong one never goes unnoticed.
  const ascii = String.fromCharCode(...Array.from({ length: 95 }, (_, i) => 32 + i));
  const text = `Hello, World!\n${ascii} é ü ñ € 日本 я`;
  await act({ type: 'type', captureId, text });
  await eventually(value, text);

  await target.evaluate(() => {
    window.events = [];
    for (const name of ['dblclick', 'contextmenu'])
      addEventListener(name, (e) => {
        e.preventDefault();
        window.events.push(name);
      });
  });
  await act({ type: 'double_click', ...at(0.5, 0.5) });
  await eventually(() => target.evaluate(() => window.events.join()), 'dblclick');
  await act({ type: 'right_click', ...at(0.5, 0.5) });
  await eventually(() => target.evaluate(() => window.events.join()), 'dblclick,contextmenu');

  await act({ type: 'press', captureId, keys: 'ctrl+a' });
  await act({ type: 'press', captureId, keys: 'backspace' });
  await eventually(value, '');

  // The same keys several times: three letters go, one stays.
  await act({ type: 'type', captureId, text: 'abcd' });
  await eventually(value, 'abcd');
  await act({ type: 'press', captureId, keys: 'backspace', times: 3 });
  await eventually(value, 'a');

  // Three clicks select the line, so typing replaces it.
  await act({ type: 'type', captureId, text: ' whole line' });
  await eventually(value, 'a whole line');
  const line = await target.evaluate(() => {
    const box = document.querySelector('textarea').getBoundingClientRect();
    const [x, y] = window.shift;
    return [(box.left + 30 + x) / screen.width, (box.top + 10 + y) / screen.height];
  });
  await act({ type: 'triple_click', ...at(...line) });
  await eventually(
    () =>
      target.evaluate(() => {
        const field = document.querySelector('textarea');
        return `${field.selectionStart}-${field.selectionEnd}`;
      }),
    '0-12',
  );
  await act({ type: 'type', captureId, text: 'new' });
  await eventually(value, 'new');

  // Buttons and held keys arrive as a person's would.
  await target.evaluate(() => {
    window.events = [];
    addEventListener('click', (e) => window.events.push(`click ${e.ctrlKey} ${e.shiftKey}`));
    addEventListener('auxclick', (e) => {
      e.preventDefault();
      window.events.push(`aux ${e.button}`);
    });
    addEventListener('mousedown', (e) => e.button === 1 && e.preventDefault());
  });
  await act({ type: 'click', ...at(0.1, 0.5), hold: 'ctrl+shift' });
  await eventually(() => target.evaluate(() => window.events.join()), 'click true true');
  // Elsewhere, or the two would be a double click.
  await act({ type: 'click', ...at(0.15, 0.7) });
  await eventually(
    () => target.evaluate(() => window.events.join()),
    'click true true,click false false',
  );
  await act({ type: 'middle_click', ...at(0.1, 0.5) });
  await eventually(
    () => target.evaluate(() => window.events.join()),
    'click true true,click false false,aux 1',
  );

  // A drag: the button goes down at one place, travels, and comes up at the other.
  await target.evaluate(() => {
    window.drag = { moves: 0 };
    addEventListener('mousedown', (e) => (window.drag.down = [e.screenX, e.screenY]));
    addEventListener('mousemove', (e) => {
      if (e.buttons === 1 && window.drag.down && !window.drag.up) window.drag.moves += 1;
    });
    addEventListener('mouseup', (e) => (window.drag.up = [e.screenX, e.screenY]));
  });
  const [from, to] = [at(0.1, 0.4), at(0.2, 0.8)];
  await act({ type: 'drag', ...from, toX: to.x, toY: to.y });
  await eventually(() => target.evaluate(() => Boolean(window.drag.up)), true);
  const drag = await target.evaluate(() => window.drag);
  const near = ([x, y], fx, fy) =>
    Math.abs(x - size[0] * fx) <= 2 && Math.abs(y - size[1] * fy) <= 2;
  assert.ok(near(drag.down, 0.1, 0.4) && near(drag.up, 0.2, 0.8), JSON.stringify(drag));
  assert.ok(drag.moves >= 3, JSON.stringify(drag));
  assert.match(await refusal({ type: 'drag', ...from, toX: width, toY: 5 }), /outside the capture/);

  // Beside the text field, and below the browser's own bars.
  await act({ type: 'scroll', ...at(0.1, 0.6), direction: 'down', amount: 3 });
  await eventually(() => target.evaluate(() => scrollY > 50), true);
  await act({ type: 'scroll', ...at(0.1, 0.6), direction: 'right', amount: 3 });
  await eventually(() => target.evaluate(() => scrollX > 50), true);

  // The stop keys, pressed as real keys while another program is in front.
  await act({ type: 'press', captureId, keys: 'ctrl+shift+f12' });
  await eventually(async () => (await call('get_control')).value.allowed, false);
  assert.equal(await refusal({ type: 'click', ...at(0.5, 0.5) }), 'Computer control is off.');
});
