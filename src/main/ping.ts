import type { PingResult } from '../shared/ipc';

/**
 * Checks that a server answers. Any response below 500 counts as up: an API
 * often has nothing at `/` and answers 404, which still proves it is running.
 * 5xx (for example 502 from the proxy while the app is down) counts as down.
 */
export async function pingServer(
  serverUrl: string,
  { timeoutMs = 5000, fetchImpl = fetch }: { timeoutMs?: number; fetchImpl?: typeof fetch } = {},
): Promise<PingResult> {
  const started = performance.now();
  try {
    const res = await fetchImpl(serverUrl, {
      method: 'HEAD',
      cache: 'no-store',
      credentials: 'omit',
      signal: AbortSignal.timeout(timeoutMs),
    });
    return {
      ok: res.status < 500,
      status: res.status,
      latencyMs: Math.round(performance.now() - started),
    };
  } catch (err) {
    return {
      ok: false,
      status: null,
      latencyMs: Math.round(performance.now() - started),
      error: err instanceof Error ? err.message : String(err),
    };
  }
}
