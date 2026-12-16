// The app updates itself, on Windows, as an installed copy does: an older build
// is installed, a newer one is served from a local stand-in for the releases,
// signed with a key made for this test only. Nobody uses the app, so it
// installs the update at start, starts again and reports the new version.
//   node e2e/update-windows.mjs
// Builds two test copies (with the `e2e` feature, so the window can be read;
// never in a release), installs them for the current user and starts them.
// For CI: it replaces the installed LuckyPlans of whoever runs it.
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { chromium } from 'playwright-core';
import { current } from '../scripts/version.mjs';

assert.equal(process.platform, 'win32', 'Windows only');
const PORT = 8742;
const BASE = `http://127.0.0.1:${String(PORT)}`;
const OLD = '0.0.1';
const NEW = current();
const work = mkdtempSync(join(tmpdir(), 'luckyplans-update-'));
const served = join(work, 'served');
const APP = join(process.env.LOCALAPPDATA, 'LuckyPlans', 'luckyplans-desktop.exe');
const SETTINGS = join(process.env.APPDATA, 'xyz.luckyplans.desktop', 'settings.json');
const SURVIVES = 'https://survives-the-update.example.com';

function run(command, args, env = {}) {
  console.info(`> ${command} ${args.join(' ')}`);
  const result = spawnSync(command, args, {
    stdio: 'inherit',
    shell: true,
    env: { ...process.env, ...env },
  });
  assert.equal(result.status, 0, `${command} failed`);
}

const tauri = (args, env) => run('npx', ['tauri', ...args], env);
const powershell = (code) =>
  String(spawnSync('powershell', ['-NoProfile', '-Command', code]).stdout).trim();
const fileVersion = (path) => powershell(`(Get-Item '${path}').VersionInfo.ProductVersion`);
const running = () =>
  powershell(
    'Get-Process luckyplans-desktop -ErrorAction SilentlyContinue | ForEach-Object { $_.Id }',
  )
    .split(/\s+/)
    .filter(Boolean);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

async function until(what, check, seconds) {
  for (let i = 0; i < seconds; i++) {
    const value = await check().catch(() => undefined);
    if (value) return value;
    await sleep(1000);
  }
  throw new Error(`Gave up waiting: ${what}`);
}

// A test key, never the release key: its password is empty.
const key = join(work, 'test.key');
tauri(['signer', 'generate', '--ci', '-w', key, '-p', '""']);
const pubkey = readFileSync(`${key}.pub`, 'utf8').trim();

/** A test build: our local server and test key, plain http allowed (never in a release). */
function build(version) {
  const config = join(work, `config-${version}.json`);
  writeFileSync(
    config,
    JSON.stringify({
      version,
      bundle: { createUpdaterArtifacts: true },
      plugins: {
        updater: {
          pubkey,
          endpoints: [`${BASE}/releases/latest/download/latest.json`],
          dangerousInsecureTransportProtocol: true,
        },
      },
    }),
  );
  tauri(['build', '--debug', '--features', 'e2e', '--bundles', 'nsis', '--config', config], {
    TAURI_SIGNING_PRIVATE_KEY: key,
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: '',
  });
  const setup = resolve(`src-tauri/target/debug/bundle/nsis/LuckyPlans_${version}_x64-setup.exe`);
  const copy = join(work, `setup-${version}.exe`);
  copyFileSync(setup, copy);
  copyFileSync(`${setup}.sig`, `${copy}.sig`);
  return copy;
}

const newer = build(NEW);
const older = build(OLD);

// The releases, as GitHub lays them out.
const name = `LuckyPlans_${NEW}_x64-setup.exe`;
mkdirSync(join(served, `releases/download/v${NEW}`), { recursive: true });
mkdirSync(join(served, 'releases/latest/download'), { recursive: true });
copyFileSync(newer, join(served, `releases/download/v${NEW}`, name));
const platform = {
  url: `${BASE}/releases/download/v${NEW}/${name}`,
  signature: readFileSync(`${newer}.sig`, 'utf8').trim(),
};
writeFileSync(
  join(served, 'releases/latest/download/latest.json'),
  JSON.stringify({
    version: NEW,
    pub_date: new Date().toISOString().replace(/\.\d+Z$/, 'Z'),
    platforms: { 'windows-x86_64-nsis': platform, 'windows-x86_64': platform },
  }),
);
const asked = [];
const server = createServer((request, response) => {
  asked.push(request.url);
  try {
    response.end(readFileSync(join(served, decodeURIComponent(request.url))));
  } catch {
    response.writeHead(404).end();
  }
}).listen(PORT, '127.0.0.1');

let browser;
try {
  for (const id of running()) spawnSync('taskkill', ['/pid', id, '/t', '/f']);
  run(`"${older}"`, ['/S']);
  assert.equal(fileVersion(APP), OLD);
  // What the person set must survive the update.
  mkdirSync(join(SETTINGS, '..'), { recursive: true });
  writeFileSync(SETTINGS, JSON.stringify({ serverUrl: SURVIVES }));

  const first = spawn(APP, [], { stdio: 'ignore', detached: true });
  const firstPid = String(first.pid);
  first.unref();

  // It finds the update, installs it, ends, and the installer starts the new version.
  await until('the new version installed', async () => fileVersion(APP) === NEW, 240);
  await until(
    'the new version running',
    async () => running().length > 0 && !running().includes(firstPid),
    120,
  );
  assert.ok(asked.includes('/releases/latest/download/latest.json'), asked.join());
  assert.ok(
    asked.some((url) => url.endsWith(name)),
    asked.join(),
  );

  // It says so in its window.
  browser = await until(
    'the window of the new version',
    () => chromium.connectOverCDP('http://127.0.0.1:9333'),
    120,
  );
  const page = await until('its page', async () => browser.contexts()[0]?.pages()[0], 60);
  await page.waitForSelector('h1');
  const call = (command) =>
    page.evaluate((what) => window.__TAURI_INTERNALS__.invoke(what), command);
  assert.equal(await call('version'), NEW);
  assert.equal(await call('get_server_url'), SURVIVES);
  const update = await until(
    'the new version to check again',
    async () => {
      const state = await call('get_update');
      return state.checkedAt === null ? undefined : state;
    },
    60,
  );
  assert.equal(update.mode, 'install');
  assert.equal(update.phase.state, 'idle', JSON.stringify(update));
  console.info(`Updated from ${OLD} to ${NEW}; the server address survived.`);
} finally {
  await browser?.close().catch(() => undefined);
  for (const id of running()) spawnSync('taskkill', ['/pid', id, '/t', '/f']);
  server.close();
  rmSync(SETTINGS, { force: true });
  rmSync(work, { recursive: true, force: true });
}
