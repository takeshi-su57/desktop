import { useState, type MouseEvent } from 'react';
import { desktop, messageOf, type Action, type Capture, type ControlState } from '../api';
import { DisplaySelect, useDisplays } from './displays';
import { Button, Card, ErrorText, inputClass } from './ui';

const POINT_ACTIONS = [
  ['click', 'Click'],
  ['double_click', 'Double-click'],
  ['triple_click', 'Triple-click'],
  ['right_click', 'Right-click'],
  ['middle_click', 'Middle-click'],
  ['move', 'Move only'],
] as const;

/** Look at a display, and act on it by hand: the same capture and checks as for the agent. */
export function ScreenCard({ control }: { control: ControlState | null }) {
  const screen = useDisplays();
  const { displayId } = screen;
  const [capture, setCapture] = useState<Capture | null>(null);
  const [pointAction, setPointAction] = useState<(typeof POINT_ACTIONS)[number][0]>('click');
  const [text, setText] = useState('');
  const [keys, setKeys] = useState('');
  const [error, setError] = useState<string | null>(null);

  const attempt = async (work: () => Promise<void>) => {
    setError(null);
    try {
      await work();
    } catch (err) {
      setError(messageOf(err));
    }
  };

  const look = () =>
    attempt(async () => {
      if (displayId !== null) setCapture(await desktop.capture(displayId));
    });

  const act = (action: Action) =>
    attempt(async () => {
      await desktop.runAction(action);
    });

  const actAt = (event: MouseEvent<HTMLImageElement>) => {
    if (!capture) return;
    const box = event.currentTarget.getBoundingClientRect();
    const inside = (value: number, size: number) =>
      Math.min(size - 1, Math.max(0, Math.floor(value * size)));
    void act({
      type: pointAction,
      captureId: capture.id,
      x: inside((event.clientX - box.left) / box.width, capture.width),
      y: inside((event.clientY - box.top) / box.height, capture.height),
    });
  };

  const canAct = capture !== null && control?.allowed === true && !control.agent;

  return (
    <Card title="Screen">
      <div className="flex flex-wrap items-center gap-2">
        <DisplaySelect label="Display" {...screen} />
        <Button tone="primary" disabled={displayId === null} onClick={() => void look()}>
          Capture
        </Button>
        <select
          aria-label="What a click on the capture does"
          className={inputClass}
          value={pointAction}
          disabled={!canAct}
          onChange={(event) => {
            setPointAction(event.target.value as typeof pointAction);
          }}
        >
          {POINT_ACTIONS.map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </select>
      </div>

      {capture ? (
        <img
          src={capture.image}
          alt="Captured screen"
          draggable={false}
          onClick={canAct ? actAt : undefined}
          className={`w-full rounded border border-neutral-200 dark:border-neutral-800 ${
            canAct ? 'cursor-crosshair' : ''
          }`}
        />
      ) : (
        <p className="text-neutral-500">
          Nothing captured yet. A capture made here stays on this computer.
        </p>
      )}

      <div className="flex flex-wrap gap-2">
        <input
          aria-label="Text to type"
          placeholder="Text to type"
          className={`${inputClass} flex-1`}
          value={text}
          onChange={(event) => {
            setText(event.target.value);
          }}
        />
        <Button
          disabled={!canAct || !text}
          onClick={() => {
            if (capture) void act({ type: 'type', captureId: capture.id, text });
          }}
        >
          Type
        </Button>
        <input
          aria-label="Keys to press"
          placeholder="ctrl+a"
          className={`${inputClass} w-28`}
          value={keys}
          onChange={(event) => {
            setKeys(event.target.value);
          }}
        />
        <Button
          disabled={!canAct || !keys}
          onClick={() => {
            if (capture) void act({ type: 'press', captureId: capture.id, keys });
          }}
        >
          Press
        </Button>
      </div>
      <ErrorText>{error}</ErrorText>
    </Card>
  );
}
