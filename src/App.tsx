import { useEffect, useState } from 'react';
import {
  desktop,
  type AccountState,
  type AgentState,
  type ControlState,
  type RoomState,
  type UpdateState,
} from './api';
import iconUrl from './assets/icon.svg';
import { AccountCard } from './components/AccountCard';
import { AgentCard } from './components/AgentCard';
import { ControlCard } from './components/ControlCard';
import { RoomCard } from './components/RoomCard';
import { ScreenCard } from './components/ScreenCard';
import { ServerCard } from './components/ServerCard';
import { UpdateCard, UpdateStatus } from './components/UpdateCard';

export function App() {
  const [version, setVersion] = useState('');
  const [account, setAccount] = useState<AccountState | null>(null);
  const [agent, setAgent] = useState<AgentState | null>(null);
  const [control, setControl] = useState<ControlState | null>(null);
  const [update, setUpdate] = useState<UpdateState | null>(null);
  const [room, setRoom] = useState<RoomState | null>(null);

  useEffect(() => {
    void desktop.version().then(setVersion);
    void desktop.getControl().then(setControl);
    void desktop.getAccount().then(setAccount);
    void desktop.getAgent().then(setAgent);
    void desktop.getUpdate().then(setUpdate);
    void desktop.getRoom().then(setRoom);
    const stops = [
      desktop.onControl(setControl),
      desktop.onAccount(setAccount),
      desktop.onAgent(setAgent),
      desktop.onUpdate(setUpdate),
      desktop.onRoom(setRoom),
    ];
    // Once someone types or clicks here, an update never closes the window by itself.
    const used = () => {
      void desktop.noteUse();
      for (const name of ['keydown', 'pointerdown'] as const) removeEventListener(name, used, true);
    };
    for (const name of ['keydown', 'pointerdown'] as const) addEventListener(name, used, true);
    return () => {
      for (const stop of stops) stop();
      for (const name of ['keydown', 'pointerdown'] as const) removeEventListener(name, used, true);
    };
  }, []);

  return (
    <>
      <header className="flex items-center gap-2 border-b border-neutral-200 px-4 py-3 dark:border-neutral-800">
        <img src={iconUrl} alt="" className="size-6 rounded" />
        <h1 className="flex-1 text-base font-semibold">LuckyPlans</h1>
        <UpdateStatus update={update} />
        <span className="text-xs text-neutral-500">{version}</span>
      </header>
      <main className="mx-auto max-w-4xl space-y-4 p-4">
        <UpdateCard update={update} />
        <AccountCard account={account} />
        <AgentCard agent={agent} account={account} control={control} />
        <RoomCard room={room} account={account} control={control} />
        <ControlCard control={control} />
        <ScreenCard control={control} />
        <ServerCard />
      </main>
    </>
  );
}
