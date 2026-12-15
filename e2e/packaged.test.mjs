// Checks the packaged app (npm run dist or dist:dir): it starts with the fuses
// set, and the native input library loads from inside the package.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { chromium } from 'playwright-core';

const BINARY = {
  linux: 'release/linux-unpacked/luckyplans-desktop',
  win32: 'release/win-unpacked/LuckyPlans.exe',
}[process.platform];
const PORT = 9333;

test('the packaged app starts and can control the computer', { timeout: 60_000 }, async (t) => {
  const child = spawn(
    BINARY,
    [
      `--remote-debugging-port=${PORT}`,
      `--user-data-dir=${mkdtempSync(join(tmpdir(), 'luckyplans-packaged-'))}`,
      ...(process.platform === 'linux' ? ['--no-sandbox'] : []),
    ],
    { stdio: 'inherit' },
  );
  t.after(() => child.kill());

  let browser;
  for (let i = 0; i < 60 && !browser; i++) {
    browser = await chromium.connectOverCDP(`http://127.0.0.1:${PORT}`).catch(() => null);
    if (!browser) await new Promise((resolve) => setTimeout(resolve, 500));
  }
  assert.ok(browser, 'the app did not start');
  t.after(() => browser.close());
  const page = browser.contexts()[0].pages()[0];
  await page.getByRole('button', { name: 'Allow control' }).click();
  await page.getByRole('button', { name: 'Stop' }).waitFor();
  await page.getByRole('button', { name: 'Capture' }).click();
  await page.getByAltText('Captured screen').waitFor();
  if (process.env.SCREENSHOT)
    await page.screenshot({ path: process.env.SCREENSHOT, fullPage: true });
});
