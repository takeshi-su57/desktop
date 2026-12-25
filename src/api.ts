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
  /** Whether the agent has control, and not the person in the window. */
  agent: boolean;
  stopShortcut: string;
  /** Why this computer cannot be controlled, or null. */
  unavailable: string | null;
  /** Newest first. */
  activity: { id: number; at: number; text: string; error: string | null }[];
}

/** The live connection to the server, open while someone is signed in. */
export type Link =
  | { state: 'off' }
  | { state: 'connecting' }
  | { state: 'connected'; version: string; runState: string }
  | { state: 'waiting'; reason: string; retrySeconds: number };

/** The token stays in the core: it is not here on purpose. */
export interface AccountState {
  /** Null when nobody is signed in. */
  email: string | null;
  displayName: string | null;
  /** Whether the sign-in is kept for the next start. */
  remembered: boolean;
  link: Link;
  notice: string | null;
}

/** What the agent was asked, did and answered. Kept until the app ends. */
export interface AgentState {
  running: boolean;
  task: string | null;
  /** The admin who gave the task in the device room; null when it was typed here. */
  from: string | null;
  /** Oldest first. */
  steps: {
    /** The person's words, and not the agent's. */
    person: boolean;
    /** For the person's words: the admin who wrote them in the device room. */
    from: string | null;
    said: string;
    actions: { text: string; error: string | null }[];
  }[];
  /** How the last run ended. */
  end: { outcome: 'done' | 'asked' | 'stopped' | 'failed'; text: string } | null;
}

/** Checked in src-tauri/src/agent.rs. */
export interface AgentOrder {
  text: string;
  displayId: number;
  /** The person agreed that captures go to the server. */
  shareCaptures: boolean;
  /** An answer or addition to the task before, and not a new task. */
  followUp: boolean;
}

/** The device room (src-tauri/src/room.rs). Its switches are turned on here only. */
export interface RoomState {
  deviceId: string;
  /** What the room calls this computer. */
  label: string;
  /** The display is visible to the server's admins. */
  sharing: boolean;
  /** Admins may give the agent a task. Off again after any stop. */
  tasks: boolean;
  displayId: number | null;
  /** Milliseconds since 1970. */
  publishedAt: number | null;
  /** Why sharing does not work right now, or why it stopped. */
  problem: string | null;
  /** What the room asked, newest first. */
  log: { at: number; text: string; error: string | null }[];
}

/** Updates, decided and installed by the core (src-tauri/src/update.rs). */
export interface UpdateState {
  /** The running version. */
  current: string;
  /** install: Windows installer copy; tell: only says a new version is out; off: not installed. */
  mode: 'install' | 'tell' | 'off';
  phase:
    | { state: 'idle' }
    | { state: 'checking' }
    | { state: 'downloading'; version: string }
    | { state: 'ready'; version: string }
    | { state: 'available'; version: string }
    | { state: 'installing'; version: string };
  /** Why the last check, download or install failed; the next check tries again. */
  error: string | null;
  /** Milliseconds since 1970. */
  checkedAt: number | null;
  releasesPage: string;
}

interface Events {
  'control-changed': ControlState;
  'account-changed': AccountState;
  'agent-changed': AgentState;
  'update-changed': UpdateState;
  'room-changed': RoomState;
}

/** Calls back on every event; returns the unsubscribe. */
function on<E extends keyof Events>(event: E, listener: (payload: Events[E]) => void): () => void {
  const listening = listen<Events[E]>(event, ({ payload }) => {
    listener(payload);
  });
  return () => {
    void listening.then((stop) => {
      stop();
    });
  };
}

/** Checked in src-tauri/src/actions.rs. */
export type Action =
  | {
      type: 'move' | 'double_click' | 'triple_click' | 'right_click' | 'middle_click';
      captureId: string;
      x: number;
      y: number;
    }
  /** `hold` keeps modifiers down for the click: ctrl, shift, ctrl+shift. */
  | { type: 'click'; captureId: string; x: number; y: number; hold?: string }
  /** Presses the left button at x, y and lets go at toX, toY. */
  | { type: 'drag'; captureId: string; x: number; y: number; toX: number; toY: number }
  | {
      type: 'scroll';
      captureId: string;
      x: number;
      y: number;
      direction: 'up' | 'down' | 'left' | 'right';
      amount: number;
    }
  | { type: 'type'; captureId: string; text: string }
  /** `times` presses the same keys again and again, at most 20 times. */
  | { type: 'press'; captureId: string; keys: string; times?: number };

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
  onControl: (listener: (state: ControlState) => void) => on('control-changed', listener),
  getAccount: () => invoke<AccountState>('get_account'),
  signIn: (email: string, password: string) => invoke<null>('sign_in', { email, password }),
  signOut: () => invoke<null>('sign_out'),
  onAccount: (listener: (state: AccountState) => void) => on('account-changed', listener),
  getAgent: () => invoke<AgentState>('get_agent'),
  /** Answers once the agent has control; the rest comes through onAgent. */
  startAgent: (order: AgentOrder) => invoke<null>('start_agent', { order }),
  onAgent: (listener: (state: AgentState) => void) => on('agent-changed', listener),
  getRoom: () => invoke<RoomState>('get_room'),
  /** A display shares it (or moves sharing there); null stops sharing. */
  setRoomSharing: (displayId: number | null) => invoke<null>('set_room_sharing', { displayId }),
  setRoomTasks: (on: boolean) => invoke<null>('set_room_tasks', { on }),
  setDeviceLabel: (label: string) => invoke<string>('set_device_label', { label }),
  onRoom: (listener: (state: RoomState) => void) => on('room-changed', listener),
  getUpdate: () => invoke<UpdateState>('get_update'),
  checkUpdate: () => invoke<UpdateState>('check_update'),
  /** On Windows the app ends, and the new version starts. */
  restartToUpdate: () => invoke<null>('restart_to_update'),
  /** Someone is using the window: an update waits for a restart or the end. */
  noteUse: () => invoke<null>('note_use'),
  onUpdate: (listener: (state: UpdateState) => void) => on('update-changed', listener),
};

/** Rust sends its errors as plain text, fit to show. */
export const messageOf = (err: unknown) => (err instanceof Error ? err.message : String(err));
