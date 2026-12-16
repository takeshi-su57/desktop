// Signs in to a small stand-in server through the window, and checks what the
// app keeps for its next start. It leaves nobody signed in.
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { test } from 'node:test';
import { WebSocketServer } from 'ws';
import { openApp } from './webview.mjs';

/** Accepts ada@example.com with "right", and counts open live links. */
async function standIn() {
  const server = createServer(async (request, response) => {
    if (request.method !== 'POST') return void response.writeHead(404).end();
    let body = '';
    for await (const part of request) body += part;
    const { email, password } = JSON.parse(body).variables;
    const right = email === 'ada@example.com' && password === 'right';
    const signInWithPassword = {
      status: 'Active',
      accessToken: 'secret-token',
      displayName: 'Ada',
    };
    response.setHeader('content-type', 'application/json');
    response.end(
      JSON.stringify(
        right
          ? { data: { signInWithPassword } }
          : { data: null, errors: [{ message: 'Unauthorized' }] },
      ),
    );
  });
  const sockets = new WebSocketServer({
    server,
    path: '/graphql',
    handleProtocols: () => 'graphql-transport-ws',
  });
  sockets.on('connection', (socket) => {
    let timer;
    socket.on('close', () => clearInterval(timer));
    socket.on('message', (data) => {
      const message = JSON.parse(data);
      const send = (reply) => socket.send(JSON.stringify(reply));
      if (message.type === 'connection_init') {
        socket.allowed = message.payload.authorization === 'Bearer secret-token';
        send({ type: 'connection_ack' });
      } else if (message.type === 'subscribe') {
        const payload = socket.allowed
          ? { data: { extensionStatus: { version: '9.9.9', runState: 'Running' } } }
          : { errors: [{ message: 'Unauthorized' }] };
        const next = () => send({ id: message.id, type: 'next', payload });
        next();
        timer = setInterval(next, 500);
      }
    });
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    links: () => [...sockets.clients].filter((socket) => socket.allowed).length,
    stop: () => {
      for (const socket of sockets.clients) socket.terminate();
      server.close();
      server.closeAllConnections();
    },
  };
}

async function eventually(what, check) {
  for (let i = 0; i < 100; i++) {
    if (await check()) return;
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.fail(`never happened: ${what}`);
}

const call = (app, command, args = {}) =>
  app.run('return window.__TAURI_INTERNALS__.invoke(args[0], args[1])', command, args);
const shows = (app, text) => app.run('return document.body.innerText.includes(args[0])', text);

/** Fills the form as React expects it, and presses Sign in. */
const submit = (app, email, password) =>
  app.run(
    `const fill = (label, value) => {
       const field = document.querySelector('input[aria-label="' + label + '"]');
       Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set.call(field, value);
       field.dispatchEvent(new Event('input', { bubbles: true }));
     };
     fill('Email', args[0]);
     fill('Password', args[1]);
     await new Promise((done) => setTimeout(done, 50));
     document.querySelector('form button[type=submit]').click();`,
    email,
    password,
  );

test('signs in, keeps the link, and forgets on sign-out', { timeout: 300_000 }, async (t) => {
  const server = await standIn();
  t.after(() => server.stop());
  let app = await openApp();
  t.after(() => app.stop());
  const before = await call(app, 'get_server_url');
  await call(app, 'set_server_url', { url: server.url });

  await submit(app, 'ada@example.com', 'wrong');
  await eventually('the refusal', () => shows(app, 'Wrong email or password.'));
  assert.equal(server.links(), 0);

  await submit(app, 'ada@example.com', 'right');
  await eventually('the link', () => shows(app, 'Connected to LuckyPlans 9.9.9'));
  assert.equal(server.links(), 1);
  const account = await call(app, 'get_account');
  assert.equal(account.email, 'ada@example.com');
  assert.ok(!JSON.stringify(account).includes('secret-token'));
  if (process.env.SCREENSHOTS) await new Promise((done) => setTimeout(done, 1000)); // let it paint
  if (process.env.SCREENSHOTS)
    writeFileSync(`${process.env.SCREENSHOTS}/account.png`, await app.screenshot());

  // Windows always has a credential store; a bare Linux has none, and says so.
  if (process.platform === 'win32') assert.equal(account.remembered, true);
  assert.equal(await shows(app, 'sign in again next time'), !account.remembered);

  await app.stop();
  await eventually('the link closed with the app', () => server.links() === 0);
  app = await openApp();
  if (account.remembered) {
    await eventually('the link after a restart', () => shows(app, 'Connected to LuckyPlans 9.9.9'));
    await app.run(
      `[...document.querySelectorAll('button')].find((b) => b.textContent === 'Sign out').click()`,
    );
    await eventually('the link closed by signing out', () => server.links() === 0);
    await app.stop();
    app = await openApp();
  }
  await new Promise((done) => setTimeout(done, 1500));
  assert.equal((await call(app, 'get_account')).email, null);
  assert.equal(server.links(), 0);
  await call(app, 'set_server_url', { url: before });
});
