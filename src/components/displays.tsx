import { useEffect, useState } from 'react';
import { desktop, type DisplayInfo } from '../api';
import { inputClass } from './ui';

/** The displays, and the one to work with: the main one at first. */
export function useDisplays() {
  const [displays, setDisplays] = useState<DisplayInfo[]>([]);
  const [displayId, setDisplayId] = useState<number | null>(null);

  useEffect(() => {
    void desktop.listDisplays().then((found) => {
      setDisplays(found);
      setDisplayId((found.find((d) => d.primary) ?? found[0])?.id ?? null);
    });
  }, []);

  return { displays, displayId, setDisplayId };
}

export function DisplaySelect({
  label,
  displays,
  displayId,
  setDisplayId,
}: ReturnType<typeof useDisplays> & { label: string }) {
  return (
    <select
      aria-label={label}
      className={inputClass}
      value={displayId ?? ''}
      onChange={(event) => {
        setDisplayId(Number(event.target.value));
      }}
    >
      {displays.map((display) => (
        <option key={display.id} value={display.id}>
          {display.label}
          {display.primary ? ' (main)' : ''}
        </option>
      ))}
    </select>
  );
}
