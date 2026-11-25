import { expect, test } from 'bun:test';
import type { EntryStatus } from './ipc';
import { nameGroups, unifyEdits, type NameRow } from './reviewNames';

const file = 'config/collapsiblegroups/lang/en_us.json';
const row = (key: string, source: string, translated: string | null, status: EntryStatus = 'passed'): NameRow =>
  ({ id: { file, key: `collapsible_groups.group.${key}`, source_digest: key }, source_text: source, translated_text: translated, status });

// Lines from FTB Evolution 2 as one job rendered them across batches.
const metalZoneIron = row('better_blockz_metal_zone_iron', 'Better Blockz: Metal Zone Iron', 'Better Blockz: 금속 구역 철');
const luxeGold = row('better_blockz_luxe_gold', 'Better Blockz: Luxe Gold', '베터 블록즈: 럭스 금');
const ironSlate = row('better_blockz_iron_slate', 'Better Blockz: Iron Slate', '베터 블록즈: 철 슬레이트', 'warning');
const autocrafters = row('cable_tiers_creative_autocrafters', 'Cabletiers: Creative Autocrafters', 'Cabletiers: 크리에이티브 자동 제작기');
const constructors = row('cable_tiers_creative_constructors', 'Cabletiers: Creative Constructors', '케이블 티어: 크리에이티브 구성기', 'tm_hit');
const unrelated = [
  row('chisel_andesite', 'Chisel: Andesite', '끌: 안산암'),
  row('chisel_amethyst', 'Chisel: Amethyst', '끌: 자수정'),
  row('elevators', 'Elevators', '엘리베이터'),
  row('better_blockz_lave', 'Better Blockz: Lave', '라브 블록'),
  row('better_blockz_mint', 'Better Blockz: Mint', null, 'pending'),
  row('better_blockz_bitt', 'Better Blockz: Bitt', 'Better Blockz: Bitt', 'skipped'),
];

test("groups the owner's mixed renderings and leaves consistent or headless rows out", () => {
  const groups = nameGroups([metalZoneIron, ...unrelated, luxeGold, autocrafters, ironSlate, constructors]);
  expect(groups.map(({ key, source, variants, members }) => ({ key, source, variants, rows: members.length }))).toEqual([
    { key: 'betterblockz', source: 'Better Blockz', variants: [{ head: '베터 블록즈', rows: 2 }, { head: 'Better Blockz', rows: 1 }], rows: 3 },
    { key: 'cabletiers', source: 'Cabletiers', variants: [{ head: 'Cabletiers', rows: 1 }, { head: '케이블 티어', rows: 1 }], rows: 2 },
  ]);
  expect(nameGroups([metalZoneIron, ...unrelated])).toEqual([]);
});

test('an edit swaps only the head and keeps the separator and remainder byte-exact', () => {
  const groups = nameGroups([metalZoneIron, luxeGold, ironSlate, autocrafters, constructors,
    row('cable_tiers_elite_exporters', 'Cabletiers: Elite Exporters', ' 케이블티어 :  엘리트 반출기'),
    row('cable_tiers_mega_importers', 'Cabletiers: Mega Importers', 'ケーブルティアーズ：メガ搬入機')]);
  const blockz = groups.find(g => g.key === 'betterblockz')!, tiers = groups.find(g => g.key === 'cabletiers')!;
  expect(unifyEdits(blockz, '베터 블록즈')).toEqual([{ id: metalZoneIron.id, text: '베터 블록즈: 금속 구역 철' }]);
  expect(unifyEdits(blockz, 'Better Blockz')).toEqual([
    { id: luxeGold.id, text: 'Better Blockz: 럭스 금' },
    { id: ironSlate.id, text: 'Better Blockz: 철 슬레이트' },
  ]);
  expect(unifyEdits(tiers, '케이블 티어').map(e => e.text)).toEqual([
    '케이블 티어: 크리에이티브 자동 제작기', ' 케이블 티어 :  엘리트 반출기', '케이블 티어：メガ搬入機',
  ]);
});

test('a source head is a short capitalised label; spelling variants of it share a group', () => {
  const groups = nameGroups([
    autocrafters, constructors,
    row('cable_tiers_elite_importers', 'Cable Tiers: Elite Importers', '케이블 티어즈: 엘리트 반입기'),
    row('lowercase', 'right click: open', '우클릭: 열기'), row('lowercase_2', 'right click: close', '오른쪽 클릭: 닫기'),
    row('long', 'Modular Force Field System Projector: Range', '모듈식 역장: 범위'), row('long_2', 'Modular Force Field System Projector: Speed', 'MFFS 프로젝터: 속도'),
    row('placeholder', '%s: %d', '%s: %d개'), row('placeholder_2', '%s: %d', '%s：%d개'),
    row('code', '§6Chisel§r: Marble', '§6끌§r: 대리석'), row('code_2', '§6Chisel§r: Basalt', 'Chisel: 현무암'),
    row('lines', 'Welcome\nNote: Read', '환영해요\n참고: 읽기'), row('lines_2', 'Welcome\nNote: Read more', '어서 와요\n메모: 더 읽기'),
    row('one', 'X: Axis', 'X: 축'), row('one_2', 'X: Axis line', '엑스: 축선'),
    row('chisel', 'Chisel: Marble', '끌 %s: 대리석'), row('chisel_2', 'Chisel: Basalt', 'Chisel: 현무암'),
  ]);
  expect(groups.map(g => [g.source, g.variants.map(v => v.head), g.members.length])).toEqual([
    ['Cabletiers', ['Cabletiers', '케이블 티어', '케이블 티어즈'], 3],
  ]);
});
