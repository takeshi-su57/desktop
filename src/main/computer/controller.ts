import {
  computerActionSchema,
  describeAction,
  looksLikeSecret,
  parseKeys,
  type ComputerAction,
} from '../../shared/actions';
import type { ActivityEntry, Capture, ControlState } from '../../shared/ipc';
import type { InputDriver, Point } from './input';

/**
 * The gate in front of the mouse and keyboard. Whoever asks (the window today,
 * an agent later) goes through `run`, and every check is made here, right
 * before the action. See SECURITY.md.
 */

export const CONTROL_LIMITS = {
  /** Actions in any minute. */
  maxPerMinute: 60,
  /** An action must be decided on a capture no older than this. */
  maxCaptureAgeMs: 2 * 60_000,
  maxActivity: 50,
} as const;

export interface ControllerDeps {
  /** Null when this computer cannot be controlled; `unavailable` says why. */
  driver: InputDriver | null;
  unavailable: string | null;
  stopShortcut: string;
  capture(displayId: number): Promise<Capture>;
  toScreenPoint(capture: Capture, point: Point): Point;
  onChange(state: ControlState): void;
  now?: () => number;
}

export class ComputerController {
  private allowed = false;
  private latest: Capture | null = null;
  private activity: ActivityEntry[] = [];
  private recent: number[] = [];
  private nextId = 1;
  private readonly now: () => number;

  constructor(private readonly deps: ControllerDeps) {
    this.now = deps.now ?? Date.now;
  }

  state(): ControlState {
    return {
      allowed: this.allowed,
      stopShortcut: this.deps.stopShortcut,
      unavailable: this.deps.unavailable,
      activity: this.activity,
    };
  }

  /** The person's switch. Off at every start and never saved. */
  setAllowed(allowed: boolean): void {
    if (allowed && !this.deps.driver)
      throw new Error(this.deps.unavailable ?? 'This computer cannot be controlled.');
    if (allowed === this.allowed) return;
    this.allowed = allowed;
    this.record(allowed ? 'control allowed' : 'control stopped');
  }

  async look(displayId: number): Promise<Capture> {
    const capture = await this.deps.capture(displayId);
    this.latest = capture;
    return capture;
  }

  /** Checks and performs one action. Throws a message fit to show. */
  run(input: unknown): void {
    const parsed = computerActionSchema.safeParse(input);
    if (!parsed.success) throw new Error('That is not a valid action.');
    const action = parsed.data;
    try {
      this.perform(action);
    } catch (err) {
      this.record(describeAction(action), err instanceof Error ? err.message : String(err));
      throw err;
    }
    this.record(describeAction(action));
  }

  private perform(action: ComputerAction): void {
    const { driver } = this.deps;
    if (!driver || !this.allowed) throw new Error('Computer control is off.');
    const capture = this.latest;
    if (capture?.id !== action.captureId)
      throw new Error('The screen was captured again since: decide on the newest capture.');
    const now = this.now();
    if (now - capture.takenAt > CONTROL_LIMITS.maxCaptureAgeMs)
      throw new Error('That capture is too old: capture the screen again.');
    this.recent = this.recent.filter((time) => now - time < 60_000);
    if (this.recent.length >= CONTROL_LIMITS.maxPerMinute)
      throw new Error('Too many actions in a minute: wait a moment.');

    if (action.type === 'type') {
      if (looksLikeSecret(action.text))
        throw new Error('Private keys and recovery phrases are never typed for anyone.');
      this.recent.push(now);
      driver.type(action.text);
      return;
    }
    if (action.type === 'press') {
      const combo = parseKeys(action.keys);
      this.recent.push(now);
      driver.press(combo);
      return;
    }

    if (action.x >= capture.width || action.y >= capture.height)
      throw new Error('That point is outside the capture.');
    const point = this.deps.toScreenPoint(capture, action);
    this.recent.push(now);
    driver.move(point);
    if (action.type === 'click') driver.click('left');
    else if (action.type === 'double_click') driver.click('left', true);
    else if (action.type === 'right_click') driver.click('right');
    else if (action.type === 'scroll')
      driver.scroll(action.direction === 'down' ? action.amount : -action.amount);
  }

  private record(text: string, error: string | null = null): void {
    const entry = { id: this.nextId++, at: this.now(), text, error };
    this.activity = [entry, ...this.activity].slice(0, CONTROL_LIMITS.maxActivity);
    this.deps.onChange(this.state());
  }
}
