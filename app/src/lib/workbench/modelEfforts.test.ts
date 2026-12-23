import { expect, test } from 'bun:test';
import type { Settings } from './ipc';
import { selectedEfforts, unavailableEffort } from './modelEfforts';

const luna = 'ollama/luna', other = 'lm-studio/luna';

test('a level belongs to one full model id, whatever roles share it', () => {
  const saved: Settings['model_efforts'] = { [other]: 'high' };
  const rows = selectedEfforts([luna, luna, other, ''], saved, { [luna]: 'low' }, () => ['low', 'medium', 'high']);
  expect(rows.map(({ id, value }) => [id, value])).toEqual([[luna, 'low'], [other, 'high']]);
  expect(rows.some(unavailableEffort)).toBe(false);
});

test('a level the model no longer has stays visible as one it does not have', () => {
  for (const remaining of [[], ['low'], undefined] as const) {
    const [row] = selectedEfforts([luna], { [luna]: 'medium' }, {}, () => remaining);
    expect([row!.value, unavailableEffort(row!)]).toEqual(['medium', true]);
  }
});
