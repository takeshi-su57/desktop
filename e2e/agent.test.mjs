// The agent on a real screen, with a stand-in for the model: it gets captures,
// its actions arrive in another program, and it ends when the person stops it.
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { test } from 'node:test';
import { chromium } from 'playwright-core';
import { eventually, standIn } from './server.mjs';
import { openApp } from './webview.mjs';

const json = (value) => '```json\n' + JSON.stringify(value) + '\n```';

test('the agent works on a task, and the person can stop it', { timeout: 300_000 }, async (t) => {
  const asked = [];
  let think;
  const server = await standIn(
    (text, jpeg) => {
      asked.push(text);
      if (process.env.SCREENSHOTS)
        writeFileSync(`${process.env.SCREENSHOTS}/agent-${String(asked.length)}.jpg`, jpeg);
      return think(text);
    },
    { before: true },
  );
  t.after(() => server.stop());
  const app = await openApp({ LUCKYPLANS_SIGN_IN_CAPTURES: '1' });
  t.after(() => app.stop());
  const call = (command, args = {}) =>
    app.run('return window.__TAURI_INTERNALS__.invoke(args[0], args[1])', command, args);

  const before = await call('get_server_url');
  await call('set_server_url', { url: server.url });
  t.after(() => call('set_server_url', { url: before }).catch(() => undefined));
  await call('sign_in', { email: 'ada@example.com', password: 'right' });

  // Another program over the whole screen.
  const browser = await chromium.launch({
    headless: false,
    channel: process.platform === 'win32' ? 'msedge' : undefined,
    args: ['--kiosk', '--window-position=0,0', '--window-size=1920,1080'],
    chromiumSandbox: false,
  });
  t.after(() => browser.close());
  const target = await (await browser.newContext({ viewport: null })).newPage();
  await target.setContent(`<body style="margin:0">
    <textarea style="position:fixed;left:25vw;top:25vh;width:50vw;height:50vh"></textarea>`);
  await target.bringToFront();
  await new Promise((done) => setTimeout(done, 2000));

  /** Gives a task through the form, as a person does. */
  const order = (text) =>
    app.run(
      `const set = (element, key, value) => {
         const type = element.tagName === 'TEXTAREA' ? HTMLTextAreaElement : HTMLInputElement;
         Object.getOwnPropertyDescriptor(type.prototype, key).set.call(element, value);
       };
       const field = document.querySelector('textarea[aria-label=Task]');
       const form = field.closest('form');
       set(field, 'value', args[0]);
       field.dispatchEvent(new Event('input', { bubbles: true }));
       const share = form.querySelector('input[type=checkbox]');
       if (!share.checked) share.click();
       await new Promise((done) => setTimeout(done, 100));
       form.querySelector('button[type=submit]').click();`,
      text,
    );
  const state = () => call('get_agent');
  const ended = () => eventually('the end', async () => (await state()).running === false);

  think = (text) => {
    const [, width, height] = /Capture: (\d+) x (\d+) pixels/.exec(text).map(Number);
    // First a closer look at the middle of the screen, then the click in that picture.
    if (!text.includes('zoom to') && !text.includes('click at'))
      return json({
        say: 'I look closer.',
        actions: [
          {
            type: 'zoom',
            x: Math.round(width / 4),
            y: Math.round(height / 4),
            width: Math.round(width / 2),
            height: Math.round(height / 2),
          },
        ],
      });
    if (!text.includes('click at'))
      return json({
        say: 'I write it into the field.',
        actions: [
          { type: 'click', x: Math.round(width / 2), y: Math.round(height / 2) },
          { type: 'type', text: 'Hello from the agent' },
        ],
      });
    return json({ say: 'The field says hello.', status: 'done' });
  };
  await order('Write hello into the field');
  await eventually('the first step', () => asked.length > 0);
  await ended();
  const result = await state();
  assert.deepEqual(
    result.end,
    { outcome: 'done', text: 'The field says hello.' },
    JSON.stringify(result),
  );
  assert.equal(
    await target.evaluate(() => document.querySelector('textarea').value),
    'Hello from the agent',
  );
  assert.match(asked[0], /^Step 1 of at most 40\.\nTask: Write hello into the field\n/);
  assert.match(asked[0], /\nActions: v2\n?/);
  assert.match(asked[1], /It shows only the part you zoomed to/);
  assert.match(asked[1], /1\. zoom to \d+ x \d+ at \d+, \d+: done/);
  assert.match(asked[2], /1\. click at \d+, \d+: done\n2\. type 20 characters: done/);
  assert.doesNotMatch(asked[2], /zoomed to/);
  // A server from before conversations per computer is asked as before.
  assert.ok(server.agentDevices.length > 0);
  assert.ok(
    server.agentDevices.every((device) => device === null),
    String(server.agentDevices),
  );
  assert.equal((await call('get_control')).allowed, false);
  if (process.env.SCREENSHOTS) {
    await new Promise((done) => setTimeout(done, 1500)); // let it paint
    writeFileSync(`${process.env.SCREENSHOTS}/agent-done.png`, await app.screenshot());
  }

  // It thinks and thinks, and the person presses Stop.
  think = () => undefined;
  await order('Now something else');
  await eventually('the next task', () => asked.length === 4);
  assert.match(asked[3], /The person says: Now something else/);
  const { allowed, agent } = await call('get_control');
  assert.deepEqual([allowed, agent], [true, true]);
  await assert.rejects(call('capture', { displayId: 0 }), /agent is using/);
  await call('set_control_allowed', { allowed: false });
  await ended();
  assert.equal((await state()).end.outcome, 'stopped');
  await call('sign_out');
});
