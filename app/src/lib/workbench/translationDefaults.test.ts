import { expect, test } from 'bun:test';
import { isDefaultTuning, translationDefaults, tuningFacts, type Tuning } from './translationDefaults';

const number = (value: number) => new Intl.NumberFormat('ko').format(value);
const defaults: Tuning = { translation: { ...translationDefaults }, compact_short_batches: true };

test('defaults add nothing to the start row', () => {
  expect(isDefaultTuning(defaults)).toBe(true);
  expect(tuningFacts(defaults, 'ko', number)).toEqual([]);
});

test('every changed setting shows once, in settings order', () => {
  const tuning: Tuning = {
    translation: {
      ...translationDefaults, max_concurrent: 8, max_batch_chars: 4000, max_refine: 0,
      speech_level: 'polite', term_style: 'transliterate', use_graph: false, no_tm: true,
    },
    compact_short_batches: false,
  };
  expect(isDefaultTuning(tuning)).toBe(false);
  expect(tuningFacts(tuning, 'ko', number)).toEqual([
    '동시 8', '요청당 4,000자', '수정 0번', '말투 해요체', '용어 소리대로 표기',
    '이름 먼저 번역 끔', '번역 메모리 끔', '짧은 줄 묶어 번역 끔',
  ]);
  expect(tuningFacts({ ...defaults, translation: { ...translationDefaults, batch_size: 12 } }, 'en', String)).toEqual(['Lines/request: 12']);
});

test('the mods left out from the start are no choice of the person’s, any other list is', () => {
  const skipping = (skip_mods: string[]): Tuning => ({ ...defaults, translation: { ...translationDefaults, skip_mods } });
  expect(isDefaultTuning(skipping(translationDefaults.skip_mods.toReversed()))).toBe(true);
  for (const [mods, fact] of [[[], '빼는 모드 0'], [[...translationDefaults.skip_mods, 'create'], '빼는 모드 11']] as const) {
    expect(isDefaultTuning(skipping([...mods]))).toBe(false);
    expect(tuningFacts(skipping([...mods]), 'ko', number)).toEqual([fact]);
  }
});

test('an explicit ceiling equal to the automatic one still counts as a choice', () => {
  const tuning: Tuning = { ...defaults, translation: { ...translationDefaults, max_concurrent: 15 } };
  expect(isDefaultTuning(tuning)).toBe(false);
  expect(tuningFacts(tuning, 'ko', number)).toEqual(['동시 15']);
});
