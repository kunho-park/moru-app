import { expect, test } from 'bun:test';
import type { Locale } from './ipc';
import { publicationCopy, publicationStage } from './publication';

const site = 'https://moru.gg';
const example = {
  state: 'completed', is_example: false, is_mock: false, publication: null, publication_pending: false,
} satisfies Parameters<typeof publicationStage>[0];
const receipt = { pack_id: 'pack-example', url: `${site}/ko/pack/pack-example` };

test('only completed real translation jobs can offer sharing', () => {
  expect(publicationStage(example, site, false)).toBe('ready');
  expect(publicationStage(example, 'http://127.0.0.1:4194', false)).toBe('ready');
  expect(publicationStage(example, null, false)).toBe('unavailable');
  for (const job of [
    { ...example, state: 'running' as const },
    { ...example, is_example: true },
    { ...example, is_mock: true },
  ]) expect(publicationStage(job, site, false)).toBe('ineligible');
});

test('a known failure is retryable but an unconfirmed registration is not a receipt', () => {
  expect(publicationStage(example, site, true)).toBe('failed');
  expect(publicationStage({ ...example, publication_pending: true }, site, true)).toBe('unconfirmed');
  expect(publicationStage({ ...example, publication_pending: true, publication: receipt }, site, true)).toBe('published');
});

test('every desktop locale has consent, pending, and receipt actions', () => {
  const locales: Locale[] = ['ko', 'en', 'ja', 'zh-CN'];
  for (const locale of locales) {
    const text = publicationCopy(locale);
    expect(Object.values(text).every(value => value.trim().length > 0)).toBe(true);
    expect(text.submit).not.toBe(text.openPublication);
  }
});
