import { expect, test } from 'bun:test';
import { resumeFact, resumeTime } from './autoResume';
import type { AutoResume } from './ipc';

const now = new Date(2026, 4, 2, 14, 0).getTime();
const at = (hours: number) => now + hours * 3_600_000;
const view: AutoResume = { on: true, at_ms: at(3), probing: false, needs_approval: false, error: null };

test('the time a job goes on carries its day only when that is not today', () => {
  expect(resumeTime(at(3), now, 'en')).toBe('05:00 PM');
  expect(resumeTime(at(11), now, 'en')).toBe('May 3, 01:00 AM');
});

test('a paused job says when it goes on, asks again, waits its turn or waits for the person', () => {
  const fact = (change: Partial<AutoResume>) => resumeFact({ ...view, ...change }, now, 'en');
  expect(fact({})).toBe('Continues at 05:00 PM');
  expect(fact({ probing: true })).toBe('Checks again at 05:00 PM');
  expect(fact({ at_ms: now - 1 })).toBe('Continues after the current work');
  expect(fact({ at_ms: null, needs_approval: true })).toBe('Needs your approval again');
  expect(fact({ on: false, at_ms: null })).toBeNull();
});
