import { expect, test } from 'bun:test';
import { changedSpan, diagnostic, occurrences } from './reviewText';
import { reviewCopy } from './reviewCopy';

test('literal occurrence counts match native non-overlapping replacements', () => {
  expect(occurrences('aaaaa', 'aa')).toBe(2);
  expect(occurrences('Key key key', 'key')).toBe(2);
  expect(occurrences('가격 $& · $&', '$&')).toBe(2);
  expect(occurrences('empty search', '')).toBe(0);
});

test('inline review highlights preserve surrounding text, Unicode and insertions', () => {
  expect(changedSpan('광석 𠀀 발견', '광석 𠀁 발견')).toEqual({ prefix: '광석 ', before: '𠀀', after: '𠀁', suffix: ' 발견' });
  expect(changedSpan('', '%1$s')).toEqual({ prefix:'', before:'', after:'%1$s', suffix:'' });
  expect(changedSpan('ABAB', 'AB')).toEqual({ prefix:'AB', before:'AB', after:'', suffix:'' });
});

test('diagnostics localize native evidence but do not guess at provider errors', () => {
  const t = reviewCopy('ko');
  expect(diagnostic("Glossary term mismatch: source has 'Wilds' but translation doesn't contain '황야'", t)).toBe('작업 용어집: Wilds → 황야');
  expect(diagnostic('placeholder {{ARG1}} dropped (1x); it must appear exactly as in the source', t)).toBe('자리표시자 {{ARG1}} · 1× 빠짐');
  expect(diagnostic('unknown response from the provider', t)).toBeNull();
});
