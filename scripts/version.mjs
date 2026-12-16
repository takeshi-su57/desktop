#!/usr/bin/env node
// The app's version has one source: `version` in src-tauri/Cargo.toml (Cargo.lock
// keeps a copy, which `cargo --locked` checks). The app shows it, and the
// installers and the update manifest are named after it.
//   node scripts/version.mjs                 prints it
//   node scripts/version.mjs bump <patch|minor|major>
//   node scripts/version.mjs set <x.y.z>
// Changes both files and prints the new version. Never commits.
import { readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../src-tauri/', import.meta.url));
const MANIFEST = `${root}Cargo.toml`;
const LOCK = `${root}Cargo.lock`;
const NAME = 'luckyplans-desktop';
const SEMVER = /^(\d+)\.(\d+)\.(\d+)$/;

/** The `version = "…"` line of [package] in Cargo.toml. */
const PACKAGE_VERSION = /^(\[package\]\n(?:(?!\[)[^\n]*\n)*?version = ")([^"]+)(")/m;
/** The lock's entry for this package. */
const LOCK_VERSION = new RegExp(`^(name = "${NAME}"\\nversion = ")([^"]+)(")`, 'm');

export function current() {
  const found = PACKAGE_VERSION.exec(readFileSync(MANIFEST, 'utf8'));
  if (!found) throw new Error('No version in [package] of Cargo.toml');
  return found[2];
}

export function bump(version, kind) {
  const parts = SEMVER.exec(version);
  if (!parts) throw new Error(`Not a plain x.y.z version: ${version}`);
  const [major, minor, patch] = parts.slice(1).map(Number);
  switch (kind) {
    case 'major':
      return `${String(major + 1)}.0.0`;
    case 'minor':
      return `${String(major)}.${String(minor + 1)}.0`;
    case 'patch':
      return `${String(major)}.${String(minor)}.${String(patch + 1)}`;
    default:
      throw new Error(`Unknown bump: ${String(kind)}`);
  }
}

export function set(version) {
  if (!SEMVER.test(version)) throw new Error(`Not a plain x.y.z version: ${version}`);
  for (const [file, pattern] of [
    [MANIFEST, PACKAGE_VERSION],
    [LOCK, LOCK_VERSION],
  ]) {
    const text = readFileSync(file, 'utf8');
    if (!pattern.test(text)) throw new Error(`No version of ${NAME} in ${file}`);
    writeFileSync(file, text.replace(pattern, `$1${version}$3`));
  }
  return version;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [command, value] = process.argv.slice(2);
  if (command === undefined) console.info(current());
  else if (command === 'bump') console.info(set(bump(current(), value)));
  else if (command === 'set') console.info(set(value));
  else throw new Error(`Unknown command: ${command}`);
}
