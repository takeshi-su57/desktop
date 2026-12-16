// The device room on a real screen, with a stand-in server: the person shares,
// an admin gives the agent a task over the live link, and any stop ends tasks
// from the room. The agent's actions arrive in another program.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { chromium } from 'playwright-core';
import { eventually, standIn } from './server.mjs';
import { openApp } from './webview.mjs';

const json = (value) => '```json\n' + JSON.stringify(value) + '\n```';

test(
  'the room sees only what is shared, and gives tasks only while allowed',
  { timeout: 300_000 },
  async (t) => {
    let think = () => undefined;
    const server = await standIn((text) => think(text));
    const { room } = server;
    t.after(() => server.stop());
    const app = await openApp({ LUCKYPLANS_SIGN_IN_CAPTURES: '1' });
    t.after(() => app.stop());
    const call = (command, args = {}) =>
      app.run('return window.__TAURI_INTERNALS__.invoke(args[0], args[1])', command, args);

    const before = await call('get_server_url');
    await call('set_server_url', { url: server.url });
    t.after(() => call('set_server_url', { url: before }).catch(() => undefined));

    // Nothing is shared, and nothing can be, before the person signs in and says so.
    const displays = await call('list_displays');
    const display = displays.find((d) => d.primary) ?? displays[0];
    await assert.rejects(call('set_room_sharing', { displayId: display.id }), /Sign in first/);
    await call('sign_in', { email: 'ada@example.com', password: 'right' });
    await eventually('the live link', () => server.links() > 0);
    assert.equal((await call('get_room')).sharing, false);
    await assert.rejects(call('set_room_tasks', { on: true }), /Share with the room first/);
    await new Promise((done) => setTimeout(done, 1000));
    assert.equal(room.shares.length, 0);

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

    await call('set_room_sharing', { displayId: display.id });
    await eventually('a share', () => room.shares.some((share) => share.capture));
    const first = room.shares.find((share) => share.capture);
    assert.equal(first.sharing, true);
    assert.equal(first.controlAllowed, false);
    assert.match(first.deviceId, /^[0-9a-f-]{36}$/);
    assert.match(first.capture, /^data:image\/jpeg;base64,/);
    assert.ok(first.display.width <= 1280 && first.display.width > 0);
    assert.equal(first.agent.state, 'idle');

    const answered = (id) => room.reports.find((report) => report.id === id);
    const give = (id, type, text) => room.push({ id, type, text, by: 'Grace', ageMs: 50 });

    // Sharing is not taking tasks.
    give('t1', 'task', 'Write hello into the field');
    await eventually('an answer', () => answered('t1'));
    assert.equal(answered('t1').ok, false);
    assert.match(answered('t1').message, /off on this computer/);

    // With both switches on, a task from the room starts the agent here.
    await call('set_room_tasks', { on: true });
    await eventually('tasks published', () => room.shares.at(-1).controlAllowed === true);
    think = (text) => {
      const [, width, height] = /Capture: (\d+) x (\d+) pixels/.exec(text).map(Number);
      if (!text.includes('click at'))
        return json({
          say: 'I write it into the field.',
          actions: [
            { type: 'click', x: Math.round(width / 2), y: Math.round(height / 2) },
            { type: 'type', text: 'Hello from the room' },
          ],
        });
      return json({ say: 'The field says hello.', status: 'done' });
    };
    give('t2', 'task', 'Write hello into the field');
    await eventually('the task taken', () => answered('t2'));
    assert.equal(answered('t2').ok, true, answered('t2').message);
    await eventually('the end', async () => (await call('get_agent')).end?.outcome === 'done');
    const agent = await call('get_agent');
    assert.equal(agent.from, 'Grace');
    assert.equal(
      await target.evaluate(() => document.querySelector('textarea').value),
      'Hello from the room',
    );
    await eventually('the end published', () => room.shares.at(-1).agent.by === 'Grace');
    // The agent's conversation is this computer's own.
    assert.ok(server.agentDevices.length > 0);
    assert.ok(
      server.agentDevices.every((device) => device === first.deviceId),
      String(server.agentDevices),
    );

    // The room may stop a run; tasks are then off until the person says otherwise.
    think = () => undefined;
    give('t3', 'task', 'Now something else');
    await eventually('at work', async () => (await call('get_control')).agent);
    give('s1', 'stop');
    await eventually('stopped', async () => (await call('get_agent')).end?.outcome === 'stopped');
    assert.equal(answered('s1').ok, true);
    let state = await call('get_room');
    assert.deepEqual([state.sharing, state.tasks], [true, false]);

    // A stop of the person does the same.
    await call('set_room_tasks', { on: true });
    await call('set_control_allowed', { allowed: false });
    assert.equal((await call('get_room')).tasks, false);

    // The room can turn sharing off (here with a publish), never on.
    room.waiting.push({ id: 'p1', type: 'pause', text: null, by: 'Grace', ageMs: 10 });
    await eventually('sharing off', async () => !(await call('get_room')).sharing);
    await eventually('the room told', () => room.shares.at(-1).sharing === false);
    assert.equal(room.shares.at(-1).capture, null);
    const count = room.shares.length;
    await new Promise((done) => setTimeout(done, 6000));
    assert.equal(room.shares.length, count, 'nothing is sent once sharing is off');
    state = await call('get_room');
    assert.ok(state.log.some((entry) => entry.text === 'Grace stopped the agent'));
    await call('sign_out');
  },
);
