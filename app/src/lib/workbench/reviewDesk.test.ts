import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type * as Reactivity from 'svelte/reactivity';
import { rowKey, type DesktopClient, type Quote, type RetranslateEvent, type ReviewPreview, type ReviewRow, type RowId } from './ipc';

import { sceneName } from './mapCopy';

// Compile runes modules (`*.svelte.ts`) so the real review desk runs here.
plugin({
  name: 'svelte-runes',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { ReviewDesk } = await import('./ReviewDesk.svelte');
// Bun resolves `svelte/reactivity` to the server build, whose sets are plain
// `Set`s nothing follows: the browser's is picked by its path.
const browser = Bun.resolveSync('svelte/reactivity', import.meta.dir).replace(/index-server\.js$/, 'index-client.js');
const { SvelteSet } = await import(browser) as typeof Reactivity;

const row = (n: number): ReviewRow => ({
  id: { file: 'config/ftbquests/quests/chapters/ores.snbt', key: `quest.${n}`, source_digest: `d${n}` },
  source_text: `Stage ${n}`, translated_text: `단계 ${n}`, status: n % 2 ? 'warning' : 'failed',
  errors: ['Missing argument'], revision: 0, reviewed: false, changed: false,
});
const rows = Array.from({ length: 120 }, (_, n) => row(n));
const cheap: Quote = { lines: 2, pays: 'money', expected_usd: 0.01, cap_usd: 0.02, spent_usd: 0, unpriced: null, minutes: null, asks_first: false };

function desk(listed = rows, quote = cheap) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  const client = {
    kind: 'native',
    async call(command: string, args: Record<string, unknown>) {
      calls.push({ command, args });
      switch (command) {
        case 'review_rows': return listed;
        case 'review_batches': return [];
        case 'retranslate_quote': return quote;
        case 'review_retranslate': return { job: null, changes: [], failures: [] };
        default: throw new Error(`unexpected ${command}`);
      }
    },
  } as unknown as DesktopClient;
  return { desk: new ReviewDesk(client, 'job-1'), calls };
}

test('what was changed before is read first, and what the reviewers corrected is told by its kind', async () => {
  const fixed = (n: number, category: 'style' | 'terminology'): ReviewRow => ({ ...row(n), corrected: { before: `전 ${n}`, category, reason: null, model: 'ollama/test' } });
  const { desk: d, calls } = desk([row(0), fixed(1, 'style'), fixed(2, 'terminology'), fixed(3, 'style')]);
  await d.reload();
  expect(calls.map(call => call.command)).toEqual(['review_batches', 'review_rows', 'review_places']);
  expect([...d.corrected].map(([category, rows]) => [category, rows.length])).toEqual([['style', 2], ['terminology', 1]]);
});

test('a row is of the mod that names itself, and a map’s rows are in the scene that shows them', async () => {
  const sign = 'level.dat!/signs/overworld';
  const listed = [row(0), { ...row(1), id: { file: sign, key: '1_64_1.front', source_digest: 'a' } }, { ...row(2), id: { file: sign, key: '9_64_9.front', source_digest: 'b' } }];
  const { desk: d } = desk(listed);
  const read = d.client.call.bind(d.client);
  Object.assign(d.client, { call: (command: string, args: { files: string[] }) => command !== 'review_places' ? read(command as never, args as never) : Promise.resolve({
    files: args.files.map(file => file === sign ? { name: null, kind: 'world' } : { name: 'FTB Quests', kind: 'quests' }),
    scenes: [{ id: 's', kind: 'world', rows: [{ file: sign, key: '9_64_9.front' }], shown: [{ row: 0, holder: 'signs', dimension: 'minecraft:the_nether', at: [9, 64, 9] }] }],
  }) });
  await d.reload();
  await Bun.sleep(0);
  expect(d.places.get(listed[0]!.id.file)).toEqual({ name: 'FTB Quests', kind: 'quests' });
  expect(d.rows.map(row => d.sceneAt(row))).toEqual([undefined, undefined, 0]);
  expect((['ko', 'en'] as const).map(locale => sceneName(d.scenes[0]!, locale))).toEqual(['표지판 · 네더 · 9 64 9', 'Signs · Nether · 9 64 9']);
});

test('translating rows again shows what it costs before anything is sent', async () => {
  const { desk: d, calls } = desk(rows, { ...cheap, pays: 'money', cap_usd: 12 });
  const sent = () => calls.filter(call => call.command === 'review_retranslate').map(call => call.args.price);
  await d.retranslate([rows[0]!, rows[1]!]);
  expect([sent(), d.priceOf([rows[1]!, rows[0]!])?.quote?.cap_usd]).toEqual([[], 12]);
  // Other rows cost something else: their price shows before they go.
  await d.retranslate([rows[2]!]);
  expect([sent(), d.priceOf([rows[0]!, rows[1]!])]).toEqual([[], null]);
  await d.retranslate([rows[2]!]);
  expect(sent()).toEqual([{ capUsd: 12, unpriced: false }]);
});

test('what a delivery left behind opens alone and picked, even while the rows still load', async () => {
  const { desk: d } = desk();
  d.filters = new SvelteSet();
  // The pane that opens asks for the rows too: both wait for one read.
  const opening = d.ensureLoaded();
  const gone: RowId = { file: 'mods/gone.jar!/a.json', key: 'a', source_digest: 'x' };
  await d.showWithheld([rows[3]!.id, gone, rows[8]!.id]);
  await opening;
  expect(d.loaded).toBe(true);
  expect(d.filtered.map(r => r.id.key)).toEqual(['quest.3', 'quest.8']);
  expect([...d.selection.keys()]).toEqual([rowKey(rows[3]!.id), rowKey(rows[8]!.id)]);
  expect(d.counts.withheld).toBe(2);
  // Clearing the filters shows every row again, and the list stays at hand.
  d.filters.clear();
  expect(d.filtered).toHaveLength(120);
  d.filters.add('withheld');
  expect(d.filtered).toHaveLength(2);
});

test('a retranslation shows the model its chain moved to, then keeps it with the draft it made', async () => {
  const preview: ReviewPreview = { job: null, changes: [], failures: [] };
  let during: string | null | undefined;
  const client = {
    kind: 'native',
    async call(command: string, _args: unknown, onEvent?: (event: RetranslateEvent) => void) {
      if (command === 'retranslate_quote') return cheap;
      if (command !== 'review_retranslate') throw new Error(`unexpected ${command}`);
      onEvent?.({ event: 'control', control_id: 'job-1:token' });
      onEvent?.({ event: 'progress', done: 0, total: 2 });
      onEvent?.({ event: 'model_switched', role: 'review', from: 'anthropic/claude-fixture', to: 'openai/gpt-6-luna', cause: 'quota' });
      during = d.retranslating?.switched;
      onEvent?.({ event: 'progress', done: 2, total: 2 });
      return preview;
    },
  } as unknown as DesktopClient;
  const d = new ReviewDesk(client, 'job-1');
  await d.price([rows[0]!, rows[1]!]);
  await d.retranslate([rows[0]!, rows[1]!]);
  expect(during).toBe('openai/gpt-6-luna');
  expect(d.retranslating).toBeNull();
  expect(d.draft).toBe(preview);
  expect(d.draftSwitched).toBe('openai/gpt-6-luna');
  // Another draft, or none, no longer came from that run.
  d.clearDraft();
  expect(d.draftSwitched).toBeNull();
});

test('editing a picture row commits in place and updates its picture group revision for redraw', async () => {
  let saved = '레벨 1';
  const pictureRow = (): ReviewRow => ({
    id: { file: 'level.dat!/pictures', key: 'wall2.0_text', source_digest: 'p0' },
    source_text: 'LEVEL 1',
    translated_text: saved,
    status: 'passed',
    errors: [],
    revision: saved === '레벨 1' ? 1 : 2,
    reviewed: true,
    changed: saved !== '레벨 1',
  });
  let mapPictureCalls = 0;
  const client = {
    kind: 'native',
    async call(command: string, args: Record<string, unknown>) {
      switch (command) {
        case 'review_batches': return [];
        case 'review_rows': return [pictureRow()];
        case 'review_places': return { files: [{ name: null, kind: 'world' }], scenes: [] };
        case 'review_edit': {
          const edit = (args.edits as { id: RowId; text: string }[])[0]!;
          return { job: null, changes: [{ id: edit.id, before: saved, after: edit.text, revision: 1, issues: [], baseline: null }], failures: [] };
        }
        case 'review_commit': {
          const preview = args.preview as ReviewPreview;
          saved = preview.changes[0]!.after;
          return { id: 1, rows: 1, undone: false };
        }
        case 'map_picture': {
          mapPictureCalls++;
          return { width: 256, height: 128, about: 'sign', before: 'data:image/png;base64,a', after: `data:image/png;base64,b${mapPictureCalls}`, left: [] };
        }
        default: throw new Error(`unexpected ${command}`);
      }
    },
  } as unknown as DesktopClient;

  const d = new ReviewDesk(client, 'job-map');
  await d.reload();
  expect(d.pictureGroups).toHaveLength(1);
  const firstRev = d.pictureGroups[0]!.revision;
  await d.pictures.ensure('wall2', firstRev);
  expect(mapPictureCalls).toBe(1);

  const issues = await d.commitEdits([{ id: d.pictureGroups[0]!.rows[0]!.id, text: '1단계' }]);
  expect(issues).toEqual([]);
  const secondRev = d.pictureGroups[0]!.revision;
  expect(secondRev).not.toBe(firstRev);
  await d.pictures.ensure('wall2', secondRev);
  expect(mapPictureCalls).toBe(2);
  expect(d.pictures.get('wall2')?.data?.after).toBe('data:image/png;base64,b2');
});
