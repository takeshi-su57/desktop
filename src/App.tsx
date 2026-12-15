import { useEffect, useState } from 'react';
import { desktop, type AccountState, type ControlState } from './api';
import iconUrl from './assets/icon.svg';
import { AccountCard } from './components/AccountCard';
import { ControlCard } from './components/ControlCard';
import { ScreenCard } from './components/ScreenCard';
import { ServerCard } from './components/ServerCard';

export function App() {
  const [version, setVersion] = useState('');
  const [account, setAccount] = useState<AccountState | null>(null);
  const [control, setControl] = useState<ControlState | null>(null);

  useEffect(() => {
    void desktop.version().then(setVersion);
    void desktop.getControl().then(setControl);
    void desktop.getAccount().then(setAccount);
    const stops = [desktop.onControl(setControl), desktop.onAccount(setAccount)];
    return () => {
      for (const stop of stops) stop();
    };
  }, []);

  return (
    <>
      <header className="flex items-center gap-2 border-b border-neutral-200 px-4 py-3 dark:border-neutral-800">
        <img src={iconUrl} alt="" className="size-6 rounded" />
        <h1 className="flex-1 text-base font-semibold">LuckyPlans</h1>
        <span className="text-xs text-neutral-500">{version}</span>
      </header>
      <main className="mx-auto max-w-4xl space-y-4 p-4">
        <AccountCard account={account} />
        <ControlCard control={control} />
        <ScreenCard control={control} />
        <ServerCard />
      </main>
    </>
  );
}
