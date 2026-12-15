import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, it } from 'vitest';
import { DEFAULT_SERVER_URL, Settings, normaliseServerUrl } from './settings';

it('accepts https and localhost http only', () => {
  expect(normaliseServerUrl(' https://api.example.com/path ')).toBe('https://api.example.com');
  expect(normaliseServerUrl('http://localhost:9000')).toBe('http://localhost:9000');
  expect(() => normaliseServerUrl('http://example.com')).toThrow('Use https://');
  expect(() => normaliseServerUrl('nope')).toThrow('Not a valid URL');
});

it('keeps the server address, and falls back when the file is damaged', () => {
  const file = join(mkdtempSync(join(tmpdir(), 'settings-')), 'settings.json');
  expect(new Settings(file).serverUrl).toBe(DEFAULT_SERVER_URL);
  new Settings(file).setServerUrl('https://api.example.com/');
  expect(new Settings(file).serverUrl).toBe('https://api.example.com');
  writeFileSync(file, '{');
  expect(new Settings(file).serverUrl).toBe(DEFAULT_SERVER_URL);
});
