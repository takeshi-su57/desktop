import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

/** The Rust side (src-tauri/src/lib.rs): every call the window can make. */

export interface Ping {
  ok: boolean;
  status: number | null;
  latencyMs: number;
  error: string | null;
}

export interface DisplayInfo {
  id: number;
  label: string;
  primary: boolean;
}

export interface Capture {
  id: string;
  displayId: number;
  /** Size of the image in pixels: action points are inside it. */
  width: number;
  height: number;
  /** JPEG as a data: URL. */
  image: string;
}

export interface ControlState {
  allowed: boolean;
  stopShortcut: string;
  /** Why this computer cannot be controlled, or null. */
  unavailable: string | null;
  /** Newest first. */
  activity: { id: number; at: number; text: string; error: string | null }[];
}

/** Checked in src-tauri/src/actions.rs. */
export type Action =
  | {
      type: 'move' | 'click' | 'double_click' | 'right_click';
      captureId: string;
      x: number;
      y: number;
    }
  | {
      type: 'scroll';
      captureId: string;
      x: number;
      y: number;
      direction: 'up' | 'down';
      amount: number;
    }
  | { type: 'type'; captureId: string; text: string }
  | { type: 'press'; captureId: string; keys: string };

export const desktop = {
  version: () => invoke<string>('version'),
  getServerUrl: () => invoke<string>('get_server_url'),
  setServerUrl: (url: string) => invoke<string>('set_server_url', { url }),
  pingServer: () => invoke<Ping>('ping_server'),
  listDisplays: () => invoke<DisplayInfo[]>('list_displays'),
  capture: (displayId: number) => invoke<Capture>('capture', { displayId }),
  getControl: () => invoke<ControlState>('get_control'),
  setControlAllowed: (allowed: boolean) => invoke<null>('set_control_allowed', { allowed }),
  runAction: (action: Action) => invoke<null>('run_action', { action }),
  /** Calls back on every change; returns the unsubscribe. */
  onControl: (listener: (state: ControlState) => void): (() => void) => {
    const listening = listen<ControlState>('control-changed', (event) => {
      listener(event.payload);
    });
    return () => {
      void listening.then((stop) => {
        stop();
      });
    };
  },
};

/** Rust sends its errors as plain text, fit to show. */
export const messageOf = (err: unknown) => (err instanceof Error ? err.message : String(err));
