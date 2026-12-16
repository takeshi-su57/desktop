import { useState } from 'react';
import { desktop, messageOf, type ControlState } from '../api';
import { Button, Card, ErrorText } from './ui';

export function ControlCard({ control }: { control: ControlState | null }) {
  const [error, setError] = useState<string | null>(null);

  const [busy, setBusy] = useState(false);

  const setAllowed = async (allowed: boolean) => {
    setError(null);
    setBusy(true);
    try {
      await desktop.setControlAllowed(allowed);
    } catch (err) {
      setError(messageOf(err));
    }
    setBusy(false);
  };

  if (!control) return null;
  return (
    <Card title="Computer control">
      <div className="flex items-center justify-between gap-4">
        <p className="text-neutral-600 dark:text-neutral-300">
          {control.agent
            ? `On for the agent. Press ${control.stopShortcut} anywhere to stop.`
            : control.allowed
              ? `On: the mouse and keyboard can be used. Press ${control.stopShortcut} anywhere to stop.`
              : 'Off: the screen can be captured, but nothing is clicked or typed.'}
        </p>
        {control.allowed ? (
          <Button tone="danger" onClick={() => void setAllowed(false)}>
            Stop
          </Button>
        ) : (
          <Button
            disabled={busy || control.unavailable !== null}
            onClick={() => void setAllowed(true)}
          >
            Allow control
          </Button>
        )}
      </div>
      <ErrorText>{control.unavailable ?? error}</ErrorText>
      {control.activity.length > 0 ? (
        <ol aria-label="Activity" className="max-h-40 space-y-1 overflow-y-auto">
          {control.activity.map((entry) => (
            <li key={entry.id} className="flex gap-2">
              <time className="text-neutral-500 tabular-nums">
                {new Date(entry.at).toLocaleTimeString()}
              </time>
              <span>
                {entry.text}
                {entry.error ? (
                  <span className="text-red-600 dark:text-red-400"> · {entry.error}</span>
                ) : null}
              </span>
            </li>
          ))}
        </ol>
      ) : null}
    </Card>
  );
}
