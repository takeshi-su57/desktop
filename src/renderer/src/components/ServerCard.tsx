import { useCallback, useEffect, useState } from 'react';
import type { PingResult } from '../../../shared/ipc';
import { ask, messageOf } from '../api';
import { Button, Card, ErrorText, inputClass } from './ui';

function pingText(ping: PingResult): string {
  if (ping.ok) return `Answers in ${String(ping.latencyMs)} ms`;
  return ping.status === null
    ? `No answer: ${ping.error ?? 'unknown error'}`
    : `Down (HTTP ${String(ping.status)})`;
}

export function ServerCard() {
  const [url, setUrl] = useState('');
  const [ping, setPing] = useState<PingResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const check = useCallback(async () => {
    setPing(null);
    setError(null);
    try {
      setPing(await ask(window.desktop.pingServer()));
    } catch (err) {
      setError(messageOf(err));
    }
  }, []);

  useEffect(() => {
    void ask(window.desktop.getServerUrl()).then(setUrl);
    void ask(window.desktop.pingServer()).then(setPing);
  }, []);

  const save = async () => {
    try {
      setUrl(await ask(window.desktop.setServerUrl(url)));
      await check();
    } catch (err) {
      setError(messageOf(err));
    }
  };

  return (
    <Card title="Server">
      <div className="flex gap-2">
        <input
          aria-label="Server address"
          className={`${inputClass} flex-1 font-mono`}
          value={url}
          onChange={(event) => {
            setUrl(event.target.value);
          }}
        />
        <Button onClick={() => void save()}>Save and check</Button>
      </div>
      <p className="flex items-center gap-1.5 text-neutral-600 dark:text-neutral-300">
        <span
          aria-hidden
          className={`size-2 rounded-full ${
            ping ? (ping.ok ? 'bg-primary' : 'bg-red-500') : 'bg-neutral-400'
          }`}
        />
        {ping ? pingText(ping) : error ? 'Not checked' : 'Checking…'}
      </p>
      <ErrorText>{error}</ErrorText>
    </Card>
  );
}
