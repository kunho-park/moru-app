import { expect, test } from 'bun:test';
import { pace, reopens, reviewFigures, roughSeconds } from './runFigures';

test('pace counts lines finished since the first batch, not lines settled before it', () => {
  const start = { time: 0, done: 100 };
  expect(pace(start, 340, 1300, 120_000)).toEqual({ perMinute: 120, left: 480 });
  expect(pace(start, 340, null, 120_000)).toEqual({ perMinute: 120, left: null });
});

test('no pace before 15 s or before a line has finished', () => {
  expect(pace(null, 10, 100, 60_000)).toBeNull();
  expect(pace({ time: 0, done: 0 }, 5, 100, 14_000)).toBeNull();
  expect(pace({ time: 0, done: 5 }, 5, 100, 60_000)).toBeNull();
});

test('pace never reports negative time left', () => {
  expect(pace({ time: 0, done: 0 }, 120, 100, 60_000)?.left).toBe(0);
});

test('rough seconds round up to whole minutes, or tens below a minute', () => {
  expect(roughSeconds(3_961)).toBe(4_020);
  expect(roughSeconds(61)).toBe(120);
  expect(roughSeconds(60)).toBe(60);
  expect(roughSeconds(41)).toBe(50);
  expect(roughSeconds(0.4)).toBe(10);
});

test('a short wait counts down; a long one shows one clock time', () => {
  const now = new Date(2026, 10, 26, 1, 10).getTime();
  expect(reopens(now + 40_500, now, 'ko')).toEqual({ in: 41 });
  expect(reopens(now - 5_000, now, 'ko')).toEqual({ in: 0 });
  expect(reopens(new Date(2026, 10, 26, 1, 50).getTime(), now, 'ko')).toEqual({ at: '오전 1:50' });
  expect(reopens(new Date(2026, 10, 27, 1, 50).getTime(), now, 'ko')).toEqual({ at: '11월 27일 오전 1:50' });
});

test('review fixes change the completion figures', () => {
  const rows = ['passed', 'warning', 'failed', 'tm_hit', 'previous_version', 'previous_version', 'pending', 'skipped', 'passed'] as const;
  expect(reviewFigures(rows.map(status => ({ status })))).toEqual({ translated: 3, failed: 1, tm_hits: 1, previous: 2, pending: 1 });
});
