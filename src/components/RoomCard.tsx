import { useEffect, useState } from 'react';
import { desktop, messageOf, type AccountState, type ControlState, type RoomState } from '../api';
import { DisplaySelect, useDisplays } from './displays';
import { Button, Card, ErrorText, inputClass } from './ui';

/** Sharing this computer with the device room of the server's web app. */
export function RoomCard({
  room,
  account,
  control,
}: {
  room: RoomState | null;
  account: AccountState | null;
  control: ControlState | null;
}) {
  const screen = useDisplays();
  /** What is being typed as a new name; null shows the saved one. */
  const [label, setLabel] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    const timer = setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      clearInterval(timer);
    };
  }, []);

  if (!room || !account || !control) return null;
  if (account.email === null)
    return (
      <Card title="Device room">
        <p className="text-neutral-600 dark:text-neutral-300">
          Sign in to share this computer with the LuckyPlans web app.
        </p>
      </Card>
    );

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (err) {
      setError(messageOf(err));
    }
    setBusy(false);
  };

  const share = (on: boolean) =>
    run(() => desktop.setRoomSharing(on ? (screen.displayId ?? null) : null));

  const seconds =
    room.publishedAt === null ? null : Math.max(0, Math.round((now - room.publishedAt) / 1000));

  return (
    <Card title="Device room">
      <p className="text-neutral-600 dark:text-neutral-300">
        Admins of your LuckyPlans server can watch this computer in the web app, and give its agent
        a task. Both switches are off whenever the app starts.
      </p>

      <form
        className="flex flex-wrap items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (label !== null)
            void run(async () => {
              await desktop.setDeviceLabel(label);
              setLabel(null);
            });
        }}
      >
        <input
          aria-label="Name of this computer"
          className={inputClass}
          maxLength={60}
          value={label ?? room.label}
          onChange={(event) => {
            setLabel(event.target.value);
          }}
        />
        <Button type="submit" disabled={busy || label === null || label.trim() === room.label}>
          Rename
        </Button>
      </form>

      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1"
          checked={room.sharing}
          disabled={busy || screen.displayId === null}
          onChange={(event) => void share(event.target.checked)}
        />
        <span>
          <span className="font-medium">Share with the room.</span> A picture of the display below
          goes to the server every few seconds while it changes, with what the agent is doing.
          Admins see everything on it: close what they should not see.
        </span>
      </label>
      <DisplaySelect
        label="Display to share"
        {...screen}
        setDisplayId={(displayId) => {
          screen.setDisplayId(displayId);
          // DisplaySelect always passes the chosen display's id.
          if (room.sharing && typeof displayId === 'number')
            void run(() => desktop.setRoomSharing(displayId));
        }}
      />

      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1"
          checked={room.tasks}
          disabled={busy || !room.sharing || control.unavailable !== null}
          onChange={(event) => void run(() => desktop.setRoomTasks(event.target.checked))}
        />
        <span>
          <span className="font-medium">Take tasks from the room.</span> An admin can start the
          agent on this display: it uses your mouse and keyboard, and this window hides until it
          ends. {control.stopShortcut}, Stop, or closing this window stops it and turns this off.
        </span>
      </label>

      {room.sharing ? (
        <p role="status" className="text-neutral-500">
          {seconds === null ? 'Connecting to the room…' : `Shared · sent ${String(seconds)} s ago`}
        </p>
      ) : null}
      <ErrorText>{error ?? room.problem}</ErrorText>

      {room.log.length > 0 ? (
        <ol aria-label="From the room" className="max-h-40 space-y-1 overflow-y-auto">
          {room.log.map((entry, index) => (
            <li key={index} className="flex gap-2">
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
