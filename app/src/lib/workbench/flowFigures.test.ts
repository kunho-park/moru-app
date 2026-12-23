import { describe, expect, test } from 'bun:test';
import { duration, price, usd } from './flowFigures';
import type { Locale } from './ipc';

describe('what something costs', () => {
  test('is an estimate in the reader’s own currency beside exact dollars', () => {
    const cost = (locale: Locale) => price(0.31, locale);
    expect(cost('ko')).toEqual({ about: '약 420원', usd: '$0.31' });
    expect(cost('en')).toEqual({ about: '~$0.31', usd: '$0.31' });
    expect(cost('ja')).toEqual({ about: '約50円', usd: '$0.31' });
    expect(cost('zh-CN')).toEqual({ about: '约¥2.10', usd: '$0.31' });
    expect(price([0.24, 0.31], 'ko')).toEqual({ about: '약 320~420원', usd: '$0.24–0.31' });
  });

  test('never turns a small amount into nothing', () => {
    expect(price(0.0004, 'ko')).toEqual({ about: '1원 미만', usd: '$0.00040' });
    expect(price([0, 0.02], 'en').about).toBe('~$0.01–0.02');
    expect(price(0, 'ko').about).toBe('0원');
    expect(usd(12.4)).toBe('$12.40');
  });
});

test('a duration is as rough as a person says it', () => {
  expect(duration([9, 14], 'ko')).toBe('약 9~14분');
  expect(duration([0.2, 0.4], 'ko')).toBe('약 1분');
  expect(duration([31, 42], 'en')).toBe('~30–40 min');
  expect(duration([55, 75], 'ko')).toBe('약 55분~1시간 15분');
  expect(duration([60, 180], 'en')).toBe('~1–3 hr');
});
