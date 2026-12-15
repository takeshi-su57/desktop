import { z } from 'zod';

/**
 * What can be done on the computer. Every action names the capture it was
 * decided on, and points are pixels in that capture's image: the caller never
 * needs to know about displays or scaling.
 */

/** Keys `press` accepts, besides single letters, digits and a few signs. */
export const NAMED_KEYS = [
  'enter',
  'tab',
  'escape',
  'space',
  'backspace',
  'delete',
  'insert',
  'home',
  'end',
  'pageup',
  'pagedown',
  'up',
  'down',
  'left',
  'right',
  ...Array.from({ length: 12 }, (_, i) => `f${String(i + 1)}`),
];
export const MODIFIERS = ['ctrl', 'alt', 'shift'] as const;
export type Modifier = (typeof MODIFIERS)[number];

export interface KeyCombo {
  key: string;
  modifiers: Modifier[];
}

/** `ctrl+shift+t` → its parts. Throws a message fit to show. */
export function parseKeys(keys: string): KeyCombo {
  const parts = keys
    .toLowerCase()
    .split('+')
    .map((part) => part.trim());
  const key = parts.pop() ?? '';
  const modifiers: Modifier[] = [];
  for (const part of parts) {
    const modifier = MODIFIERS.find((m) => m === part);
    if (!modifier || modifiers.includes(modifier))
      throw new Error(`Unknown key "${part}": use ctrl, alt or shift, then one key.`);
    modifiers.push(modifier);
  }
  if (!NAMED_KEYS.includes(key) && !/^[a-z0-9\-=,./]$/.test(key))
    throw new Error(`Unknown key "${key}".`);
  return { key, modifiers };
}

const captureId = z.uuid();
const at = {
  captureId,
  x: z.int().nonnegative(),
  y: z.int().nonnegative(),
};

export const computerActionSchema = z.discriminatedUnion('type', [
  z.strictObject({ type: z.literal('move'), ...at }),
  z.strictObject({ type: z.literal('click'), ...at }),
  z.strictObject({ type: z.literal('double_click'), ...at }),
  z.strictObject({ type: z.literal('right_click'), ...at }),
  z.strictObject({
    type: z.literal('scroll'),
    ...at,
    direction: z.enum(['up', 'down']),
    /** Wheel notches. */
    amount: z.int().min(1).max(20),
  }),
  z.strictObject({ type: z.literal('type'), captureId, text: z.string().min(1).max(2000) }),
  z.strictObject({ type: z.literal('press'), captureId, keys: z.string().min(1).max(40) }),
]);

export type ComputerAction = z.infer<typeof computerActionSchema>;

/** Text that is a private key or a recovery phrase (same rule as the server's page control). */
export function looksLikeSecret(value: string): boolean {
  const text = value.trim();
  if (/^(0x)?[0-9a-f]{64}$/i.test(text)) return true;
  const words = text.split(/\s+/);
  return [12, 15, 18, 21, 24].includes(words.length) && words.every((w) => /^[a-z]{3,8}$/.test(w));
}

/** An action in words for the activity list. Typed text is never repeated. */
export function describeAction(action: ComputerAction): string {
  switch (action.type) {
    case 'type':
      return `type ${String(action.text.length)} characters`;
    case 'press':
      return `press ${action.keys}`;
    case 'scroll':
      return `scroll ${action.direction} ${String(action.amount)} at ${String(action.x)}, ${String(action.y)}`;
    default:
      return `${action.type.replace('_', ' ')} at ${String(action.x)}, ${String(action.y)}`;
  }
}
