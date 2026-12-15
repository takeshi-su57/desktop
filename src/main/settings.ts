import { readFileSync, renameSync, writeFileSync } from 'node:fs';

export const DEFAULT_SERVER_URL =
  import.meta.env.MAIN_VITE_DEFAULT_SERVER_URL ?? 'https://v0.api.luckyplans.xyz';

/**
 * Normalises a server URL typed by the person. Returns the origin
 * (scheme + host + port) or throws with a message fit to show.
 * Plain http is allowed only for localhost.
 */
export function normaliseServerUrl(input: string): string {
  let url: URL;
  try {
    url = new URL(input.trim());
  } catch {
    throw new Error('Not a valid URL.');
  }
  const isLocal = url.hostname === 'localhost' || url.hostname === '127.0.0.1';
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && isLocal)) {
    throw new Error('Use https:// (http:// is allowed only for localhost).');
  }
  return url.origin;
}

/** Settings in one JSON file. No secrets go here, and neither does the control switch. */
export class Settings {
  constructor(private readonly file: string) {}

  get serverUrl(): string {
    try {
      const saved = JSON.parse(readFileSync(this.file, 'utf8')) as { serverUrl?: unknown };
      if (typeof saved.serverUrl === 'string') return normaliseServerUrl(saved.serverUrl);
    } catch {
      // Missing or damaged file: the default applies.
    }
    return DEFAULT_SERVER_URL;
  }

  setServerUrl(input: string): string {
    const serverUrl = normaliseServerUrl(input);
    const temporary = `${this.file}.tmp`;
    writeFileSync(temporary, JSON.stringify({ serverUrl }, null, 2));
    renameSync(temporary, this.file);
    return serverUrl;
  }
}
