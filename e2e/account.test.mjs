// Signs in to the stand-in server through the window, and checks what the
// app keeps for its next start. It leaves nobody signed in.
import assert from 'node:assert/strict';
import { writeFileSync } from 'node:fs';
import { test } from 'node:test';
import { eventually, standIn } from './server.mjs';
import { openApp } from './webview.mjs';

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
