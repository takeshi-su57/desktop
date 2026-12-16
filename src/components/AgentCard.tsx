import { useState } from 'react';
import { desktop, messageOf, type AccountState, type AgentState, type ControlState } from '../api';
import { DisplaySelect, useDisplays } from './displays';
import { Button, Card, ErrorText, inputClass } from './ui';

const ENDED: Record<NonNullable<AgentState['end']>['outcome'], string> = {
  done: 'Done',
  asked: 'It needs you',
  stopped: 'Stopped',
  failed: 'It could not finish',
};

/** Gives the agent a task, and shows what it did. While it works this window is hidden. */
export function AgentCard({
  agent,
  account,
  control,
}: {
  agent: AgentState | null;
  account: AccountState | null;
  control: ControlState | null;
}) {
  const screen = useDisplays();
  const [text, setText] = useState('');
  const [share, setShare] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!agent || !account || !control) return null;
  if (account.email === null)
    return (
      <Card title="Agent">
        <p className="text-neutral-600 dark:text-neutral-300">
          Sign in to give the agent a task on this computer.
        </p>
      </Card>
    );

  const start = async (followUp: boolean) => {
    if (screen.displayId === null) return;
    setBusy(true);
    setError(null);
    try {
      await desktop.startAgent({
        text,
        displayId: screen.displayId,
        shareCaptures: share,
        followUp,
      });
      setText('');
    } catch (err) {
      setError(messageOf(err));
    }
    setBusy(false);
  };

  const ready =
    !busy && !agent.running && share && text.trim() !== '' && control.unavailable === null;

  return (
    <Card title="Agent">
      {agent.task === null ? null : (
        <div className="space-y-2">
          <p>
            <span className="font-medium">Task:</span> {agent.task}
            {agent.from === null ? null : (
              <span className="text-neutral-500"> · from {agent.from} in the device room</span>
            )}
          </p>
          <ol aria-label="Steps" className="max-h-64 space-y-2 overflow-y-auto">
            {agent.steps.map((step, index) => (
              <li key={index}>
                {step.person ? <span className="font-medium">{step.from ?? 'You'}: </span> : null}
                {step.said}
                {step.actions.map((action, at) => (
                  <div key={at} className="pl-4 text-neutral-500">
                    {action.text}
                    {action.error ? (
                      <span className="text-red-600 dark:text-red-400"> · {action.error}</span>
                    ) : null}
                  </div>
                ))}
              </li>
            ))}
          </ol>
          {agent.end ? (
            <p role="status" className="rounded-md bg-neutral-100 p-2 dark:bg-neutral-900">
              <span className="font-medium">{ENDED[agent.end.outcome]}.</span>{' '}
              {agent.end.outcome === 'stopped' ? null : agent.end.text}
            </p>
          ) : null}
        </div>
      )}

      {agent.running ? (
        <div className="flex items-center justify-between gap-4">
          <p role="status">At work. Press {control.stopShortcut} anywhere to stop.</p>
          <Button tone="danger" onClick={() => void desktop.setControlAllowed(false)}>
            Stop
          </Button>
        </div>
      ) : (
        <form
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            void start(agent.task !== null);
          }}
        >
          <textarea
            aria-label="Task"
            placeholder={agent.task === null ? 'What should it do?' : 'Answer it, or say what next'}
            rows={3}
            maxLength={1500}
            className={`${inputClass} w-full`}
            value={text}
            onChange={(event) => {
              setText(event.target.value);
            }}
          />
          <label className="flex items-start gap-2">
            <input
              type="checkbox"
              className="mt-1"
              checked={share}
              onChange={(event) => {
                setShare(event.target.checked);
              }}
            />
            <span>
              Send captures of this display to the LuckyPlans server and its AI model while the
              agent works. Close what they should not see.
            </span>
          </label>
          <div className="flex flex-wrap items-center gap-2">
            <DisplaySelect label="Display for the agent" {...screen} />
            <Button tone="primary" type="submit" disabled={!ready}>
              {busy ? 'Starting…' : agent.task === null ? 'Start' : 'Continue'}
            </Button>
            {agent.task === null ? null : (
              <Button disabled={!ready} onClick={() => void start(false)}>
                Start as a new task
              </Button>
            )}
          </div>
          <p className="text-neutral-500">
            It uses your mouse and keyboard, and this window hides until it ends. Press{' '}
            {control.stopShortcut} to stop it. Stay at the computer: it can make mistakes.
          </p>
        </form>
      )}
      <ErrorText>{error ?? control.unavailable}</ErrorText>
    </Card>
  );
}
