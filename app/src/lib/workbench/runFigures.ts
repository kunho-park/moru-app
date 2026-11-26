import type { Locale, ReviewRow } from './ipc';

/** Where the pace is measured from: the first batch and the lines settled by then. */
export type PaceStart = { time: number; done: number };

/** Lines per minute since the first batch, and the seconds left at that pace.
 * Nothing until 15 s have passed and a line has finished. */
export function pace(start: PaceStart | null, done: number, total: number | null, now: number) {
  if (!start) return null;
  const minutes = (now - start.time) / 60_000;
  const lines = done - start.done;
  if (minutes < 0.25 || lines <= 0) return null;
  const perMinute = lines / minutes;
  return { perMinute, left: total == null ? null : Math.max(0, total - done) / perMinute * 60 };
}

/** Seconds for an "≈" figure: whole minutes from a minute up, tens of seconds below. */
export function roughSeconds(seconds: number): number {
  return seconds >= 60 ? Math.ceil(seconds / 60) * 60 : Math.max(10, Math.ceil(seconds / 10) * 10);
}

/** When a provider limit lifts: a countdown for waits up to ten minutes, else the
 * clock time, with the date when it isn't today. */
export function reopens(at: number, now: number, locale: Locale): { in: number } | { at: string } {
  if (at - now <= 600_000) return { in: Math.max(0, Math.ceil((at - now) / 1000)) };
  const today = new Date(at).toDateString() === new Date(now).toDateString();
  return { at: new Intl.DateTimeFormat(locale, today
    ? { hour: 'numeric', minute: '2-digit' }
    : { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).format(at) };
}

/** Run figures recounted from the review rows, so fixes made in review show. */
export function reviewFigures(rows: readonly Pick<ReviewRow, 'status'>[]) {
  const figures = { translated: 0, failed: 0, tm_hits: 0, previous: 0, pending: 0 };
  for (const { status } of rows) {
    if (status === 'passed' || status === 'warning') figures.translated++;
    else if (status === 'failed') figures.failed++;
    else if (status === 'tm_hit') figures.tm_hits++;
    else if (status === 'previous_version') figures.previous++;
    else if (status === 'pending') figures.pending++;
  }
  return figures;
}
