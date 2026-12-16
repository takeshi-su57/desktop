#!/usr/bin/env node
// Writes latest.json, the manifest installed copies read (Tauri's updater,
// static format), from the signed installers of one release.
//   node scripts/update-manifest.mjs <version> <folder with installers and .sig> <download base URL> <out>
// The base URL is where the installers will be, e.g.
// https://github.com/takeshi-su57/desktop/releases/download/v1.2.3/
// The signature binds each installer to the version (the app requires it).
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const [version, folder, base, out] = process.argv.slice(2);
if (!version || !folder || !base?.endsWith('/') || !out)
  throw new Error('usage: update-manifest.mjs <version> <folder> <base URL ending in /> <out>');

const files = readdirSync(folder);
/** The installer whose name ends with `suffix`, and its signature. */
function entry(suffix) {
  const matches = files.filter((name) => name.endsWith(suffix) && name.includes(`_${version}_`));
  if (matches.length !== 1) throw new Error(`Expected one *${suffix} of ${version}: ${matches}`);
  const [name] = matches;
  const signature = readFileSync(join(folder, `${name}.sig`), 'utf8').trim();
  // The trusted comment inside names the version it was signed for.
  if (!Buffer.from(signature, 'base64').toString().includes(`version:${version}\n`))
    throw new Error(`${name}.sig is not signed for version ${version}`);
  return { signature, url: new URL(encodeURIComponent(name), base).href };
}

const windows = entry('-setup.exe');
const linux = entry('.deb');
const manifest = {
  version,
  notes: `LuckyPlans desktop ${version}`,
  pub_date: new Date().toISOString().replace(/\.\d+Z$/, 'Z'),
  platforms: {
    // {os}-{arch}-{installer} first, {os}-{arch} as the fallback.
    'windows-x86_64-nsis': windows,
    'windows-x86_64': windows,
    'linux-x86_64-deb': linux,
    'linux-x86_64': linux,
  },
};
writeFileSync(out, `${JSON.stringify(manifest, null, 2)}\n`);
console.info(`Wrote ${out} for ${version}`);
