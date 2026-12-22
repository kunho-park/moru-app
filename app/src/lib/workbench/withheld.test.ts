import { expect, test } from 'bun:test';
import type { Locale, Withheld } from './ipc';
import { withheldCopy, withheldCount, withheldGroups } from './withheld';

const page = (entry: string, at: number) =>
  ({ file: `mods/pnc.jar!/assets/pnc/patchouli_books/book/en_us/entries/${entry}.json`, key: `pages[${at}].text`, source_digest: `${entry}${at}` });
const outcome: Withheld = {
  rows: [
    { id: page('entity_filter', 4), status: 'failed', reasons: ['markup /$ dropped (1x); it must appear exactly as in the source', 'Placeholder count mismatch for patchouli_macro: source=4, translated=3'] },
    { id: page('lubricant', 0), status: 'failed', reasons: ['the source text changed after the translation'] },
    { id: page('entity_filter', 5), status: 'pending', reasons: [] },
    { id: page('lubricant', 1), status: 'failed', reasons: ['provider says no'] },
  ],
  files: [
    { file: 'mods/gone.jar!/assets/gone/lang/en_us.json', reason: 'not found', rows: 12 },
    { file: 'config/ftbquests/quests/chapters/a.snbt', reason: 'FTB Quests file exceeds 64 MiB', rows: 3 },
  ],
};

test('a delivery lists every file and row it went without at once', () => {
  const groups = withheldGroups(outcome, 'ko');
  expect(groups.map(group => [group.file.split('/').at(-1), group.cause, group.count])).toEqual([
    ['en_us.json', '파일 없음', 12],
    // A cause the app has no words for is shown as it came.
    ['a.snbt', 'FTB Quests file exceeds 64 MiB', 3],
    ['entity_filter.json', null, 2],
    ['lubricant.json', null, 2],
  ]);
  expect(groups[2]!.rows).toEqual([
    { id: page('entity_filter', 4), lines: ['서식 · 링크 /$ · 1× 빠짐', '자리표시자 · 4 → 3'] },
    { id: page('entity_filter', 5), lines: ['번역문 없음'] },
  ]);
  expect(groups[3]!.rows.map(row => row.lines)).toEqual([['원문이 바뀐 줄'], ['provider says no']]);
  expect(withheldCount(outcome)).toBe(19);
  expect(withheldGroups({ rows: [], files: [] }, 'ko')).toEqual([]);
});

test('every cause the app writes has words in every language', () => {
  const reasons = [
    'not found', 'mods/a.jar has no member data/a.json', 'access denied', 'disk full', 'read-only location',
    'name too long or not allowed', 'in use by another program', 'resourcepacks is a link or not a plain folder or file',
    'not a plain file', 'another file of the same path is delivered', "the file's path is not allowed on every system",
    'no resource pack or override can carry this file', 'this file type has no writer yet',
    'several mods or packs define data/a/loot_table/b.json', 'the Minecraft version is unknown, so its datapack format is too',
    'the source datapacks are for different Minecraft versions',
  ];
  const files = reasons.map(reason => ({ file: 'a', reason, rows: 1 }));
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] satisfies Locale[]) {
    const copy = withheldCopy(locale);
    const words = new Set(Object.values(copy));
    for (const group of withheldGroups({ rows: [], files }, locale)) expect(words.has(group.cause!)).toBe(true);
    expect(Object.values(copy).every(value => value.trim())).toBe(true);
  }
});
