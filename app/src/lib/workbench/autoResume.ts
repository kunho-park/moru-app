import { copy } from './copy';
import type { AutoResume, Locale } from './ipc';

/** When a paused job goes on, as a person reads it: the hour, with its day unless that is today. */
export function resumeTime(at: number, now: number, locale: Locale): string {
  const today = new Date(at).toDateString() === new Date(now).toDateString();
  const day = today ? {} : { month: 'short', day: 'numeric' } as const;
  return new Intl.DateTimeFormat(locale, { ...day, hour: '2-digit', minute: '2-digit' }).format(at);
}

/** One status line for a job a limit paused; null while the person switched it off. */
export function resumeFact({ on, at_ms, probing, needs_approval }: AutoResume, now: number, locale: Locale): string | null {
  const text = copy(locale);
  if (!on) return null;
  if (needs_approval || at_ms === null) return text.resumeApproval;
  // Its time came and nothing happened: other work goes first.
  if (at_ms <= now) return text.resumeNext;
  return (probing ? text.resumeTry : text.resumeAt).replace('{time}', resumeTime(at_ms, now, locale));
}
