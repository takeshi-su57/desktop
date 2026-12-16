// The "control is on" sign, looked for in real pictures of the screen.
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { test } from 'node:test';
import { openApp } from './webview.mjs';

const windows = process.platform === 'win32';

async function eventually(what, check) {
  for (let i = 0; i < 100; i++) {
    if (await check()) return;
    await new Promise((done) => setTimeout(done, 200));
  }
  assert.fail(`never happened: ${what}`);
}

async function open(t, env) {
  const app = await openApp(env);
  t.after(() => app.stop());
  const call = (command, args = {}) =>
    app.run('return window.__TAURI_INTERNALS__.invoke(args[0], args[1])', command, args);
  const displays = await call('list_displays');
  const displayId = (displays.find((d) => d.primary) ?? displays[0]).id;

  /** Which parts of the sign a capture shows: the label's left end, the frame's left side. */
  const look = async (name) => {
    const capture = await call('capture', { displayId });
    if (process.env.SCREENSHOTS)
      writeFileSync(
        `${process.env.SCREENSHOTS}/${name}.jpg`,
        Buffer.from(capture.image.split(',')[1], 'base64'),
      );
    const [label, frame] = await app.run(
      `const image = new Image();
       image.src = args[0];
       await image.decode();
       const canvas = document.createElement('canvas');
       canvas.width = image.width;
       canvas.height = image.height;
       const context = canvas.getContext('2d');
       context.drawImage(image, 0, 0);
       const scale = image.width / args[1];
       return [[args[1] / 2 - 225, 8], [2, image.height / scale / 2]].map(([x, y]) => {
         const [r, g, b] = context.getImageData(Math.round(x * scale), Math.round(y * scale), 1, 1).data;
         return Math.abs(r - 245) < 40 && Math.abs(g - 155) < 40 && Math.abs(b - 36) < 60;
       });`,
      capture.image,
      await app.run('return screen.width'),
    );
    return { capture, label, frame };
  };
  return { app, call, look };
}

test('the sign is on the screen exactly while control is on', { timeout: 300_000 }, async (t) => {
  const { app, call, look } = await open(t, { LUCKYPLANS_SIGN_IN_CAPTURES: '1' });
  const none = await look('sign-before');
  assert.deepEqual([none.label, none.frame], [false, false]);

  await call('set_control_allowed', { allowed: true });
  // A frame needs a see-through window: always on Windows, not on a bare X server.
  await eventually('the sign', async () => {
    const seen = await look('sign-on');
    return seen.label && seen.frame === windows;
  });

  if (!windows) {
    // The label is over our own window here, and lets the mouse through.
    const { capture } = await look('sign-on');
    await app.run('window.at = null; addEventListener("mousemove", () => (window.at = true));');
    const action = { type: 'move', captureId: capture.id, x: 0, y: 5 };
    action.x = Math.round((800 * capture.width) / (await app.run('return screen.width')));
    await call('run_action', { action });
    await eventually('the mouse under the label', () => app.run('return window.at'));
  }

  await call('set_control_allowed', { allowed: false });
  await eventually('no sign', async () => {
    const seen = await look('sign-off');
    return !seen.label && !seen.frame;
  });

  // Closing the window stops control: the app waits in the tray, without its sign.
  await call('set_control_allowed', { allowed: true });
  assert.equal(await app.close(), false, 'the app ended instead of going to the tray');
  assert.equal(await app.visible(), false, 'the window is still on the screen');
  assert.equal((await call('get_control')).allowed, false);
  await eventually('no sign once closed', async () => {
    const seen = await look('sign-closed');
    return !seen.label && !seen.frame;
  });
  // Starting the app again brings its window back. (On Linux the hand-over needs
  // a desktop session bus, which the test's virtual screen does not have.)
  if (windows) {
    app.reopen();
    await eventually('the window back', () => app.visible());
  }
});

test('captures on Windows leave the sign out', { timeout: 300_000, skip: !windows }, async (t) => {
  const { call, look } = await open(t, {});
  await call('set_control_allowed', { allowed: true });
  await new Promise((done) => setTimeout(done, 2000));
  const seen = await look('sign-left-out');
  assert.deepEqual([seen.label, seen.frame], [false, false]);
  assert.equal((await call('get_control')).allowed, true);
});
