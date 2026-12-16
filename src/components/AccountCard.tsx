import { useState } from 'react';
import { desktop, messageOf, type AccountState, type Link } from '../api';
import { Button, Card, ErrorText, inputClass } from './ui';

function linkText(link: Link): string {
  switch (link.state) {
    case 'off':
      return 'Not connected';
    case 'connecting':
      return 'Connecting…';
    case 'connected':
      return `Connected to LuckyPlans ${link.version}`;
    case 'waiting':
      return `${link.reason} Trying again in ${String(link.retrySeconds)} s.`;
  }
}

const DOT: Record<Link['state'], string> = {
  off: 'bg-neutral-400',
  connecting: 'bg-neutral-400',
  connected: 'bg-primary',
  waiting: 'bg-accent',
};

export function AccountCard({ account }: { account: AccountState | null }) {
  if (!account) return null;
  return (
    <Card title="Account">
      {account.email === null ? <SignInForm notice={account.notice} /> : <SignedIn {...account} />}
    </Card>
  );
}

function SignedIn({ email, displayName, remembered, link }: AccountState) {
  return (
    <>
      <div className="flex items-center justify-between gap-4">
        <p className="min-w-0 truncate">
          {displayName ? `${displayName} · ` : ''}
          <span className="text-neutral-600 dark:text-neutral-300">{email}</span>
        </p>
        <Button onClick={() => void desktop.signOut()}>Sign out</Button>
      </div>
      <p role="status" className="flex items-center gap-1.5 text-neutral-600 dark:text-neutral-300">
        <span aria-hidden className={`size-2 shrink-0 rounded-full ${DOT[link.state]}`} />
        {linkText(link)}
      </p>
      {remembered ? null : (
        <p className="text-neutral-500">
          This computer has no place to keep the sign-in safely, so you sign in again next time.
        </p>
      )}
    </>
  );
}

function SignInForm({ notice }: { notice: string | null }) {
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const signIn = async () => {
    setBusy(true);
    setError(null);
    try {
      await desktop.signIn(email, password);
    } catch (err) {
      setError(messageOf(err));
      setBusy(false);
    }
    setPassword('');
  };

  return (
    <form
      className="space-y-3"
      onSubmit={(event) => {
        event.preventDefault();
        void signIn();
      }}
    >
      {notice ? <p role="status">{notice}</p> : null}
      <div className="flex flex-wrap gap-2">
        <input
          aria-label="Email"
          placeholder="Email"
          type="email"
          autoComplete="username"
          required
          className={`${inputClass} flex-1`}
          value={email}
          onChange={(event) => {
            setEmail(event.target.value);
          }}
        />
        <input
          aria-label="Password"
          placeholder="Password"
          type="password"
          autoComplete="current-password"
          required
          className={`${inputClass} flex-1`}
          value={password}
          onChange={(event) => {
            setPassword(event.target.value);
          }}
        />
        <Button tone="primary" type="submit" disabled={busy}>
          {busy ? 'Signing in…' : 'Sign in'}
        </Button>
      </div>
      <ErrorText>{error}</ErrorText>
    </form>
  );
}
