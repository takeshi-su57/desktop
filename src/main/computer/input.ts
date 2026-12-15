import { createRequire } from 'node:module';
import type { KeyCombo } from '../../shared/actions';

/** Hands: the only file that touches the native mouse and keyboard library. */

export interface Point {
  x: number;
  y: number;
}

/** Points are physical screen pixels. */
export interface InputDriver {
  move(point: Point): void;
  click(button: 'left' | 'right', double?: boolean): void;
  /** Wheel notches; positive is down. */
  scroll(notches: number): void;
  type(text: string): void;
  press(combo: KeyCombo): void;
}

/** The part of @nut-tree-fork/libnut-* that is used. */
interface Libnut {
  moveMouse(x: number, y: number): void;
  mouseClick(button: string, double: boolean): void;
  scrollMouse(x: number, y: number): void;
  typeString(text: string): void;
  keyTap(key: string, modifiers: string[]): void;
}

/** One wheel notch in the library's unit: raw wheel delta on Windows, clicks on X11. */
const NOTCH = process.platform === 'win32' ? 120 : 1;

const PACKAGES: Partial<Record<NodeJS.Platform, string>> = {
  win32: '@nut-tree-fork/libnut-win32',
  linux: '@nut-tree-fork/libnut-linux',
};

/** US layout: the key under each symbol that needs Shift. */
const SHIFTED: Record<string, string> = Object.fromEntries(
  Array.from('~!@#$%^&*()_+{}|:"<>?').map((symbol, index) => [
    symbol,
    "`1234567890-=[]\\;',./"[index] ?? '',
  ]),
);

/**
 * Typing on X11 goes key by key: the library's own typeString drops Shift for
 * symbols there ("!" comes out as "1"), silently.
 */
function typeByKeys(native: Libnut, text: string): void {
  for (const char of text.replaceAll('\r\n', '\n')) {
    if (char === '\n' || char === '\r') native.keyTap('enter', []);
    else if (char === '\t') native.keyTap('tab', []);
    else if (char === ' ') native.keyTap('space', []);
    else if (/[A-Z]/.test(char)) native.keyTap(char.toLowerCase(), ['shift']);
    else if (SHIFTED[char]) native.keyTap(SHIFTED[char], ['shift']);
    else native.keyTap(char, []);
  }
}

/** Loads the driver, or throws with the reason this computer cannot be controlled. */
export function loadInputDriver(): InputDriver {
  const name = PACKAGES[process.platform];
  if (!name) throw new Error('Computer control works on Windows and Linux (X11) only for now.');
  if (process.platform === 'linux' && process.env.XDG_SESSION_TYPE === 'wayland')
    throw new Error('Computer control does not work on Wayland: sign in to an X11 (Xorg) session.');
  const native = createRequire(import.meta.url)(name) as Libnut;

  return {
    move: ({ x, y }) => {
      native.moveMouse(x, y);
    },
    click: (button, double = false) => {
      native.mouseClick(button, double);
    },
    scroll: (notches) => {
      native.scrollMouse(0, -notches * NOTCH);
    },
    type: (text) => {
      // The library keeps one byte of each character: "\u672c" would be typed as ",".
      if (!/^[\x20-\x7e\r\n\t]*$/.test(text))
        throw new Error('Only plain English letters, digits and symbols can be typed for now.');
      if (process.platform === 'linux') {
        typeByKeys(native, text);
        return;
      }
      text.split(/\r?\n/).forEach((line, index) => {
        if (index > 0) native.keyTap('enter', []);
        if (line) native.typeString(line);
      });
    },
    press: ({ key, modifiers }) => {
      native.keyTap(
        key,
        modifiers.map((m) => (m === 'ctrl' ? 'control' : m)),
      );
    },
  };
}
