import { describe, expect, it } from 'vitest';
import { computerActionSchema, describeAction, looksLikeSecret, parseKeys } from './actions';

const captureId = '3f0c8a52-6a55-4a0e-9d4c-0a54f9a3b111';

describe('parseKeys', () => {
  it('splits modifiers from the key', () => {
    expect(parseKeys('Ctrl+Shift+T')).toEqual({ key: 't', modifiers: ['ctrl', 'shift'] });
    expect(parseKeys('pagedown')).toEqual({ key: 'pagedown', modifiers: [] });
  });

  it.each(['', 'ctrl', 'win+r', 'meta+l', 'ctrl+ctrl+a', 'a+b', 'printscreen'])(
    'refuses %j',
    (keys) => {
      expect(() => parseKeys(keys)).toThrow('Unknown key');
    },
  );
});

describe('computerActionSchema', () => {
  it('takes known actions and refuses everything else', () => {
    const ok = (value: unknown) => computerActionSchema.safeParse(value).success;
    expect(ok({ type: 'click', captureId, x: 1, y: 2 })).toBe(true);
    expect(ok({ type: 'click', captureId, x: -1, y: 2 })).toBe(false);
    expect(ok({ type: 'click', captureId, x: 1.5, y: 2 })).toBe(false);
    expect(ok({ type: 'click', captureId, x: 1, y: 2, extra: true })).toBe(false);
    expect(ok({ type: 'click', x: 1, y: 2 })).toBe(false);
    expect(ok({ type: 'run', captureId, command: 'calc' })).toBe(false);
  });
});

it('recognises keys and recovery phrases', () => {
  expect(looksLikeSecret('0x' + 'ab'.repeat(32))).toBe(true);
  expect(looksLikeSecret(Array(12).fill('apple').join(' '))).toBe(true);
  expect(looksLikeSecret('hello there')).toBe(false);
});

it('never repeats typed text', () => {
  expect(describeAction({ type: 'type', captureId, text: 'private' })).toBe('type 7 characters');
});
