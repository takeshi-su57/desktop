import type { ComputerAction } from './actions';

/** Everything the window may ask the main process, and nothing else. */

export interface PingResult {
  ok: boolean;
  status: number | null;
  latencyMs: number;
  error?: string;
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
  takenAt: number;
  /** JPEG as a data: URL. */
  image: string;
}

export interface ActivityEntry {
  id: number;
  at: number;
  text: string;
  error: string | null;
}

export interface ControlState {
  allowed: boolean;
  /** Keys that stop control from anywhere, e.g. Ctrl+Shift+F12. */
  stopShortcut: string;
  /** Why this computer cannot be controlled, or null. */
  unavailable: string | null;
  /** Newest first. */
  activity: ActivityEntry[];
}

/** Errors cross as values, so their message stays fit to show. */
export type Result<T> = { ok: true; value: T } | { ok: false; error: string };

export interface DesktopApi {
  version(): Promise<Result<string>>;
  getServerUrl(): Promise<Result<string>>;
  setServerUrl(url: string): Promise<Result<string>>;
  pingServer(): Promise<Result<PingResult>>;
  listDisplays(): Promise<Result<DisplayInfo[]>>;
  capture(displayId: number): Promise<Result<Capture>>;
  getControl(): Promise<Result<ControlState>>;
  setControlAllowed(allowed: boolean): Promise<Result<null>>;
  runAction(action: ComputerAction): Promise<Result<null>>;
  /** Calls back on every change; returns the unsubscribe. */
  onControl(listener: (state: ControlState) => void): () => void;
}

export type ApiMethod = Exclude<keyof DesktopApi, 'onControl'>;

export const channel = (method: ApiMethod) => `desktop:${method}`;
export const CONTROL_CHANGED = 'desktop:control-changed';
