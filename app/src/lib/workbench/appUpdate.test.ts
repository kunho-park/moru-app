import { expect, test } from 'bun:test';
import { updateChip, updateCopy } from './appUpdate';
import type { Locale, UpdateView } from './ipc';

const locales: Locale[] = ['ko', 'en', 'ja', 'zh-CN'];
const ready: UpdateView = { phase: 'ready', version: '2.0.1', blocked: null, error: null };

test('the chip appears only once an update is downloaded', () => {
  const text = updateCopy('ko');
  expect(updateChip(null, false, text)).toBeNull();
  for (const phase of ['idle', 'available', 'downloading', 'error'] as const) {
    expect(updateChip({ ...ready, phase }, false, text)).toBeNull();
  }
  expect(updateChip(ready, false, text)).toEqual({ label: '업데이트 · 다시 시작', waiting: false });
  expect(updateChip(ready, false, updateCopy('en'))).toEqual({ label: 'Update · Restart', waiting: false });
});

test('while work runs the chip waits and names it', () => {
  const text = updateCopy('ko');
  expect(updateChip({ ...ready, blocked: 'translating' }, false, text)).toEqual({ label: '업데이트 · 번역 중', waiting: true });
  expect(updateChip({ ...ready, blocked: 'publishing' }, false, text)?.label).toBe('업데이트 · 올리는 중');
  expect(updateChip({ ...ready, blocked: 'applying' }, false, text)?.label).toBe('업데이트 · 적용하는 중');
  expect(updateChip(ready, true, text)).toEqual({ label: '업데이트 · 설치 중', waiting: true });
});

test('every language names every state', () => {
  for (const locale of locales) {
    const text = updateCopy(locale);
    for (const value of Object.values(text)) expect(value.trim()).not.toBe('');
    for (const blocked of ['publishing', 'applying', 'translating', 'working'] as const) {
      const label = updateChip({ ...ready, blocked }, false, text)?.label ?? '';
      expect(label.startsWith(`${text.update} · `)).toBeTrue();
      expect(label).not.toContain(text.restart);
    }
  }
});
