import type { ButtonHTMLAttributes, ReactNode } from 'react';

export function Card({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="space-y-3 rounded-lg border border-neutral-200 p-4 dark:border-neutral-800">
      <h2 className="font-semibold">{title}</h2>
      {children}
    </section>
  );
}

const TONES = {
  primary: 'bg-primary text-primary-foreground hover:opacity-90',
  plain:
    'border border-neutral-300 hover:bg-neutral-100 dark:border-neutral-700 dark:hover:bg-neutral-900',
  danger: 'bg-red-600 text-white hover:bg-red-700',
};

export function Button({
  tone = 'plain',
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & { tone?: keyof typeof TONES }) {
  return (
    <button
      type="button"
      {...props}
      className={`rounded-md px-3 py-1.5 font-medium disabled:cursor-not-allowed disabled:opacity-50 ${TONES[tone]}`}
    />
  );
}

export const inputClass =
  'min-w-0 rounded-md border border-neutral-300 bg-transparent px-2 py-1.5 dark:border-neutral-700 dark:bg-neutral-950';

export function ErrorText({ children }: { children: string | null }) {
  return children ? (
    <p role="alert" className="text-red-600 dark:text-red-400">
      {children}
    </p>
  ) : null;
}
