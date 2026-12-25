import { expect, test } from 'bun:test';
import { changedSpan, diagnostic, issueLines, occurrences, placeholderParts, placeholderTokens, shownText } from './reviewText';
import { reviewCopy } from './reviewCopy';

// What moru-core's `protect` would send the model, rebuilt from the two exports.
function protect(text: string) {
  const token = new Map([...placeholderTokens(text)].map(([name, literal]) => [literal, name]));
  return placeholderParts(text).map((part, i) => i % 2 ? token.get(part) : part).join('');
}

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

test('protected tokens are numbered exactly as moru-core numbers them', () => {
  // Cases from moru-core's placeholder tests.
  expect(protect('§6Gold§r %s / %s\\n§6More§r')).toBe('{{COLOR}}Gold{{RESET}} {{ARG}} / {{ARG}}{{BR}}{{COLOR}}More{{RESET}}');
  expect(protect('§6a§r §ab§r §6c')).toBe('{{COLOR1}}a{{RESET}} {{COLOR2}}b{{RESET}} {{COLOR1}}c');
  expect(protect('$(l)Stats$()$(li):coin: 80$(li)🍂 §4Autumn§r$(li)Yield: 1$(li)Grow stages: 8$(br2)$(l)Notes$()$(li)See: $(l:trees/pams/pawpaw)Pawpaw Tree$(/l)'))
    .toBe('{{COLOR1}}Stats{{RESET1}}{{BR1}}:coin: 80{{BR1}}🍂 {{COLOR2}}Autumn{{RESET2}}{{BR1}}Yield: 1{{BR1}}Grow stages: 8{{BR2}}{{COLOR1}}Notes{{RESET1}}{{BR1}}See: {{TAG1}}Pawpaw Tree{{TAG2}}');
  expect(protect('<Error occurred, plz report to %s>')).toBe('<Error occurred, plz report to {{ARG}}>');
  expect(protect('<%s>')).toBe('<{{ARG}}>');
  expect(protect('<b>bold</b> and <color=red>red')).toBe('{{TAG1}}bold{{TAG2}} and {{TAG3}}red');
  expect(protect('Hello ${player} and {player}, $(playername)')).toBe('Hello {{VAR1}} and {{VAR2}}, {{VAR3}}');
  // `/$` closes a macro; without one it is a price, and `%p` was never a specifier here.
  expect(protect('$(item)Tiles/$ cost $5')).toBe('{{COLOR}}Tiles{{RESET}} cost $5');
  expect(protect('$5/$10 · 0.2%p · 25%ige')).toBe('$5/$10 · 0.2%p · 25%ige');
  expect(placeholderTokens('Silk Touch: %1$s').get('{{ARG}}')).toBe('%1$s');
});

test('diagnostics localize native evidence and name the placeholder the source shows', () => {
  const t = reviewCopy('ko');
  expect(diagnostic("Glossary term mismatch: source has 'Wilds' but translation doesn't contain '황야'", t)).toBe('작업 용어집: Wilds → 황야');
  expect(diagnostic('placeholder {{ARG}} dropped (1x); it must appear exactly as in the source', t, 'Silk Touch: %1$s')).toBe('자리표시자 %1$s · 1× 빠짐');
  expect(diagnostic('placeholder {{ARG2}} added or duplicated (2x); do not invent tokens', t, 'Deal %s to %d')).toBe('자리표시자 %d · 2× 추가됨');
  // A token the source never had stays as the model wrote it.
  expect(diagnostic('placeholder {{ARG1}} dropped (1x); it must appear exactly as in the source', t)).toBe('자리표시자 {{ARG1}} · 1× 빠짐');
  expect(diagnostic('Placeholder count mismatch for java_format: source=2, translated=1', t, 'Deal %s to %d')).toBe('자리표시자 %s %d · 2 → 1');
  expect(diagnostic('Unrestored placeholder tokens found: {{COLOR}}, {{X}}', t, '§6Gold')).toBe('자리표시자 {{COLOR}} → §6, {{X}}');
  expect(diagnostic('Translation is much longer than source (ratio: 3.2x)', t)).toBe('원문 대비 길이 · 3.2×');
  expect(diagnostic('missing translation for this key', t)).toBe('번역문 없음');
  expect(diagnostic('Translation appears unchanged from source', t)).toBe('원문 그대로');
  expect(diagnostic('Model request was cancelled', t)).toBe('중지됨');
  expect(diagnostic('Retranslation timed out. The provider may count calls it already started.', t)).toBe('시간 초과');
  expect(diagnostic('Model quota exhausted: You have hit your ChatGPT usage limit', t)).toBe('모델 사용량 한도');
  expect(diagnostic('Model credit exhausted: Your credit balance is too low', t)).toBe('크레딧 부족');
  expect(diagnostic('Model account refused: invalid x-api-key', t)).toBe('모델 계정 확인 필요');
  expect(diagnostic('No review answer for this row.', t)).toBe('모델 답 없음');
  expect(diagnostic('Another operation is still using this job or session.', t)).toBe('다른 작업 진행 중');
  expect(diagnostic('mods/a.jar!/assets/a/lang/en_us.json / a.b: the row changed after preview; generate a new preview', t)).toBe('미리보기 뒤에 바뀐 줄');
  expect(diagnostic('The review response was incomplete (length).', t)).toBe('모델 답 오류');
  expect(diagnostic('AI review timed out. The provider may count the request.', reviewCopy('zh-CN'))).toBe('超时');
  expect(diagnostic('Translation missing for key: create.tooltip', reviewCopy('en'))).toBe('Missing translation');
  expect(diagnostic('missing translation for this key', reviewCopy('ja'))).toBe('訳文なし');
  expect(diagnostic('unknown response from the provider', t)).toBeNull();
});

test('what a file\'s writer refuses reads as the literal it names', () => {
  const t = reviewCopy('ko');
  expect(diagnostic('markup /$ dropped (1x); it must appear exactly as in the source', t)).toBe('서식 · 링크 /$ · 1× 빠짐');
  expect(diagnostic('markup $(l:a dropped b) added or duplicated (2x); do not invent markup', t)).toBe('서식 · 링크 $(l:a dropped b) · 2× 추가됨');
  expect(diagnostic('text is too long here (40, at most 32); shorten it', t)).toBe('글자 수 초과 · 40 / 32');
  expect(diagnostic('text reads as code here; it must stay plain text', reviewCopy('en'))).toBe('Reads as code');
  expect(diagnostic('text breaks the line; it must stay on one line', reviewCopy('ja'))).toBe('改行不可');
  expect(diagnostic('the source text changed after the translation', reviewCopy('zh-CN'))).toBe('原文已更改');
  // The validator counts the same literals again; its line folds away.
  expect(issueLines([
    'markup /$ dropped (1x); it must appear exactly as in the source',
    'markup §6 dropped (1x); it must appear exactly as in the source',
    'Placeholder count mismatch for patchouli_macro: source=2, translated=1',
    'Color code count mismatch: source=1, translated=0',
    'Placeholder count mismatch for java_format: source=1, translated=0',
  ], t, '$(item)§6Tiles/$ %s', '실패')).toEqual(['서식 · 링크 /$ · 1× 빠짐', '서식 · 링크 §6 · 1× 빠짐', '자리표시자 %s · 1 → 0']);
  expect(issueLines([
    'markup $(k:jump) added or duplicated (1x); do not invent markup',
    'Extra patchouli_macro placeholders in translation',
  ], t, 'The Moon has no air.', '실패')).toEqual(['서식 · 링크 $(k:jump) · 1× 추가됨']);
});

test('what a map can not take is named without the raw message', () => {
  const t = reviewCopy('en');
  for (const [message, line] of [
    ['text is too long for a sign (4 lines of about 10 full-width or 15 Latin characters); shorten it', t.mapSign],
    ['text is too long for a hanging sign (4 lines of about 6 full-width or 10 Latin characters); shorten it', t.mapHangingSign],
    ['text is too long for a book page (14 lines); shorten it', t.mapPage],
    ['text must keep its 4 lines, blank ones included', 'Lines differ from the source’s 4'],
    ['the styled pieces changed order; keep every tag and value in the order of the source', t.mapOrder],
    ['every tag and value of the source must be there exactly once, on the line it was on, and the first of them first', t.mapMarks],
    ['the name of a function or a file changed (like quest:talk/intro); keep it exactly as in the source', t.mapId],
    ['there are words beside a value where the source has none; move them to where the source has words', t.mapPlace],
    ['a piece that can be clicked is empty; keep words in it', t.mapEvent],
    ['target selectors (@p, @a) changed; keep them exactly as in the source', t.mapSelector],
    ["a picture letter of the map's font (U+E001) is missing or new; keep each of them exactly as in the source", t.mapPicture],
    ['another name in this map has the same translation, and a command tells them apart; use a different one', t.mapSameName],
    ["text can't be written in every place its source stands in", t.mapUnwritable],
  ] as const) expect(diagnostic(message, t)).toBe(line);
  // Where a message's pieces meet is marked, and the marks are chips like any tag.
  expect(placeholderParts('Click <click:2>here<3> to join %1$s')).toEqual(['Click ', '<click:2>', 'here', '<3>', ' to join ', '%1$s', '']);
});

test('a row reads as one line per problem, with the raw catch-alls folded away', () => {
  const t = reviewCopy('ko');
  // Colour codes are counted by two native checks; the restorer repeats a token count.
  expect(issueLines([
    'Placeholder count mismatch for mc_color_section: source=2, translated=1',
    'Color code count mismatch: source=2, translated=1',
  ], t, '§6Gold§r', '실패')).toEqual(['서식 코드 §6 §r · 2 → 1']);
  expect(issueLines([
    'placeholder {{ARG}} dropped (1x); it must appear exactly as in the source',
    "Placeholder validation failed for original text: 'Silk Touch: %1$s'",
  ], t, 'Silk Touch: %1$s', '실패')).toEqual(['자리표시자 %1$s · 1× 빠짐']);
  expect(issueLines(["Placeholder validation failed for original text: 'Added %s to %s'"], t, 'Added %s to %s', '실패')).toEqual(['자리표시자 · 원문과 다름']);
  expect(issueLines(['provider says no'], t, '', '실패')).toEqual(['실패']);
});

test('a failed answer is shown and edited with the source literals', () => {
  expect(shownText({ status: 'failed', source_text: 'Hold [%1$s] for Controls', translated_text: '[{{ARG}}] 키를 눌러 조작법 보기' })).toBe('[%1$s] 키를 눌러 조작법 보기');
  expect(shownText({ status: 'failed', source_text: 'Level %s', translated_text: '레벨 {{ARG2}}' })).toBe('레벨 {{ARG2}}');
  expect(shownText({ status: 'passed', source_text: 'A {{B}}', translated_text: '가 {{B}}' })).toBe('가 {{B}}');
  expect(shownText({ status: 'failed', source_text: 'Hold', translated_text: null })).toBeNull();
});

test('every quality flaw kind localizes cleanly in all four languages', () => {
  const samples = [
    ["Translated another way elsewhere: 'Iron Blade'", 'flawUneven'],
    ["Left untranslated: 'Mira won't meet you twice'", 'flawUntranslated'],
    ["Written in another language: '打开'", 'flawScript'],
    ["Missing or changed value: '4'", 'flawValue'],
    ['Much shorter than its source: something is left out', 'flawShort'],
    ['Much longer than its source: something is added', 'flawLong'],
    ["'Pale Ink' is there twice and once in the source", 'flawRepeated'],
    ["Changes its tone within one text: '해요' and '해라'", 'flawRegister'],
    ["Wrong particle: '검을를'", 'flawGrammar'],
    ["The game cannot read '%q'", 'unreadableFormat'],
  ] as const;
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    const t = reviewCopy(locale);
    for (const [raw, key] of samples) {
      const out = diagnostic(raw, t);
      expect(out, `${locale}: ${raw}`).not.toBeNull();
      expect(out).toContain(t[key]);
    }
  }
});
