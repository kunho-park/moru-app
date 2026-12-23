import { expect, test } from 'bun:test';
import type { Withheld } from './ipc';
import { withheldCount } from './withheld';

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

test('what a delivery went without counts every row, those of whole files included', () => {
  expect(withheldCount(outcome)).toBe(19);
  expect(withheldCount({ rows: [], files: [] })).toBe(0);
});
