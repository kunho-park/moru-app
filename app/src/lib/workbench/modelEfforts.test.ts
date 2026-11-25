import { expect, test } from 'bun:test';
import type { Settings } from './ipc';
import { effortPatch, selectedEfforts, unavailableEffort } from './modelEfforts';

const luna = 'ollama/luna', other = 'lm-studio/luna';
const levels = () => ['low', 'medium', 'high'] as const;

test('shared roles edit one full model ID without touching the same slug on a different provider', () => {
  const saved: Settings['model_efforts'] = { [other]: 'high' };
  const rows = selectedEfforts([luna, luna, other, ''], saved, { [luna]: 'low' }, levels);
  expect(rows.map(({ id, value }) => [id, value])).toEqual([[luna, 'low'], [other, 'high']]);
  expect(effortPatch(saved, rows)).toEqual({ model_efforts: { [other]: 'high', [luna]: 'low' } });
  expect(saved).toEqual({ [other]: 'high' });
});

test('switching the selected model does not transfer or save its hidden draft', () => {
  const rows = selectedEfforts([other], {}, { [luna]: 'high' }, levels);
  expect(rows[0]?.value).toBe('');
  expect(effortPatch({}, rows)).toEqual({});
});

test('a removed catalogue level remains visible and cannot be saved as a new choice', () => {
  const saved: Settings['model_efforts'] = { [luna]: 'medium', [other]: 'max' };
  for (const remaining of [[], ['low'], undefined] as const) {
    const rows = selectedEfforts([luna], saved, { [luna]: 'high' }, () => remaining);
    expect(rows[0]?.value).toBe('high');
    expect(rows.some(unavailableEffort)).toBe(true);
    expect(effortPatch(saved, rows)).toBeNull();
    const reset = selectedEfforts([luna], saved, { [luna]: '' }, () => remaining);
    expect(effortPatch(saved, reset)).toEqual({ model_efforts: { [other]: 'max' } });
  }
});

test('restored saved choices are never silently replaced with default or a different supported level', () => {
  const saved: Settings['model_efforts'] = { [luna]: 'xhigh' };
  const rows = selectedEfforts([luna], saved, {}, levels);
  expect(rows[0]?.value).toBe('xhigh');
  expect(rows.some(unavailableEffort)).toBe(true);
  expect(effortPatch(saved, rows)).toEqual({});
});
