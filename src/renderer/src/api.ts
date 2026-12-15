import type { Result } from '../../shared/ipc';

/** The value of a main process call, or an Error with its message. */
export async function ask<T>(call: Promise<Result<T>>): Promise<T> {
  const result = await call;
  if (result.ok) return result.value;
  throw new Error(result.error);
}

export const messageOf = (err: unknown) => (err instanceof Error ? err.message : String(err));
