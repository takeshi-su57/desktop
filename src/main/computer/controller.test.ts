import { randomUUID } from 'node:crypto';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { Capture } from '../../shared/ipc';
import { CONTROL_LIMITS, ComputerController } from './controller';

const driver = {
  move: vi.fn(),
  click: vi.fn(),
  scroll: vi.fn(),
  type: vi.fn(),
  press: vi.fn(),
};
let now: number;

const setup = (overrides = {}) =>
  new ComputerController({
    driver,
    unavailable: null,
    stopShortcut: 'Ctrl+Shift+F12',
    capture: (displayId): Promise<Capture> =>
      Promise.resolve({
        id: randomUUID(),
        displayId,
        width: 100,
        height: 50,
        takenAt: now,
        image: '',
      }),
    toScreenPoint: (_capture, { x, y }) => ({ x: x * 2, y: y * 2 }),
    onChange: vi.fn(),
    now: () => now,
    ...overrides,
  });

beforeEach(() => {
  vi.clearAllMocks();
  now = 1_000_000;
});

describe('ComputerController', () => {
  it('does nothing until control is allowed, and again after it is stopped', async () => {
    const controller = setup();
    const { id } = await controller.look(1);
    const click = { type: 'click', captureId: id, x: 10, y: 20 };
    expect(() => {
      controller.run(click);
    }).toThrow('control is off');
    controller.setAllowed(true);
    controller.run(click);
    expect(driver.move).toHaveBeenCalledWith({ x: 20, y: 40 });
    expect(driver.click).toHaveBeenCalledExactlyOnceWith('left');
    controller.setAllowed(false);
    expect(() => {
      controller.run(click);
    }).toThrow('control is off');
    expect(driver.click).toHaveBeenCalledOnce();
  });

  it('refuses a replaced capture, an old one, and a point outside it', async () => {
    const controller = setup();
    controller.setAllowed(true);
    const first = await controller.look(1);
    const second = await controller.look(1);
    const clickOn = (captureId: string, x = 1) => {
      controller.run({ type: 'click', captureId, x, y: 1 });
    };
    expect(() => {
      clickOn(first.id);
    }).toThrow('captured again');
    expect(() => {
      clickOn(second.id, 100);
    }).toThrow('outside');
    now += CONTROL_LIMITS.maxCaptureAgeMs + 1;
    expect(() => {
      clickOn(second.id);
    }).toThrow('too old');
    expect(driver.move).not.toHaveBeenCalled();
  });

  it('limits actions per minute', async () => {
    const controller = setup();
    controller.setAllowed(true);
    const { id } = await controller.look(1);
    const press = () => {
      controller.run({ type: 'press', captureId: id, keys: 'tab' });
    };
    for (let i = 0; i < CONTROL_LIMITS.maxPerMinute; i++) press();
    expect(press).toThrow('Too many');
    now += 60_000;
    press();
    expect(driver.press).toHaveBeenCalledTimes(CONTROL_LIMITS.maxPerMinute + 1);
  });

  it('never types a secret, and never lists typed text', async () => {
    const controller = setup();
    controller.setAllowed(true);
    const { id } = await controller.look(1);
    const secret = 'ab'.repeat(32);
    expect(() => {
      controller.run({ type: 'type', captureId: id, text: secret });
    }).toThrow('never typed');
    controller.run({ type: 'type', captureId: id, text: 'hello' });
    expect(driver.type).toHaveBeenCalledExactlyOnceWith('hello');
    expect(JSON.stringify(controller.state())).not.toMatch(/hello|abab/);
  });

  it('cannot be allowed on a computer it cannot control', () => {
    const controller = setup({ driver: null, unavailable: 'Wayland' });
    expect(() => {
      controller.setAllowed(true);
    }).toThrow('Wayland');
    expect(controller.state().allowed).toBe(false);
  });
});
