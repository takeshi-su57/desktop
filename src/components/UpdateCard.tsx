import { useState } from 'react';
import { desktop, messageOf, type UpdateState } from '../api';
import { Button, ErrorText } from './ui';

/** A line beside the version: what the core knows about updates. Failures stay quiet. */
export function UpdateStatus({ update }: { update: UpdateState | null }) {
  if (!update || update.mode === 'off') return null;
  const { phase } = update;
  const text =
    phase.state === 'checking'
      ? 'Checking for updates…'
      : phase.state === 'downloading'
        ? `Downloading ${phase.version}…`
        : update.error
          ? 'Update check failed, will try again'
          : phase.state === 'idle' && update.checkedAt !== null
            ? 'Up to date'
            : '';
  const busy = phase.state === 'checking' || phase.state === 'downloading';
  return (
    <span className="flex items-center gap-2 text-xs text-neutral-500" title={update.error ?? ''}>
      {text}
      {busy ? null : (
        <button
          type="button"
          className="underline hover:text-neutral-700 dark:hover:text-neutral-300"
          onClick={() => void desktop.checkUpdate()}
        >
          Check now
        </button>
      )}
    </span>
  );
}

/** Shown when a new version is ready or out. The core decides when it may install. */
export function UpdateCard({ update }: { update: UpdateState | null }) {
  const [error, setError] = useState<string | null>(null);
  if (!update) return null;
  const { phase } = update;

  if (phase.state === 'available')
    return (
      <section className="space-y-1 rounded-lg border border-neutral-200 p-3 dark:border-neutral-800">
        <p className="font-medium">Version {phase.version} is out</p>
        <p className="text-neutral-600 dark:text-neutral-300">
          This copy cannot install it by itself. Get the new package from{' '}
          <span className="font-mono select-all">{update.releasesPage}</span>
        </p>
      </section>
    );
  if (phase.state !== 'ready' && phase.state !== 'installing') return null;

  const restart = async () => {
    setError(null);
    try {
      await desktop.restartToUpdate();
    } catch (err) {
      setError(messageOf(err));
    }
  };
  return (
    <section className="space-y-2 rounded-lg border border-neutral-200 p-3 dark:border-neutral-800">
      <div className="flex items-center justify-between gap-4">
        <p className="font-medium">
          {phase.state === 'ready'
            ? `Version ${phase.version} is ready`
            : `Installing version ${phase.version}…`}
        </p>
        <Button
          tone="primary"
          disabled={phase.state === 'installing'}
          onClick={() => void restart()}
        >
          Restart
        </Button>
      </div>
      <p className="text-neutral-600 dark:text-neutral-300">
        It also installs when you close the app. Not while control is on or the agent works.
      </p>
      <ErrorText>{error}</ErrorText>
    </section>
  );
}
