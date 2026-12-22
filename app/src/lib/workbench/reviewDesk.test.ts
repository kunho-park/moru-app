import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type * as Reactivity from 'svelte/reactivity';
import { rowKey, type AiReview, type DesktopClient, type RetranslateEvent, type ReviewPreview, type ReviewRow, type RowId } from './ipc';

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
// `Set`s; the desk's queue follows the rows it has seen through the browser's,
// so its path is picked here.
const browser = Bun.resolveSync('svelte/reactivity', import.meta.dir).replace(/index-server\.js$/, 'index-client.js');
const { SvelteSet } = await import(browser) as typeof Reactivity;

const tooLarge = 'The selected review text is too large for one request; select fewer or shorter rows.';
const row = (n: number): ReviewRow => ({
  id: { file: 'config/ftbquests/quests/chapters/ores.snbt', key: `quest.${n}`, source_digest: `d${n}` },
  source_text: `Stage ${n}`, translated_text: `단계 ${n}`, status: n % 2 ? 'warning' : 'failed',
  errors: ['Missing argument'], revision: 0, reviewed: false, changed: false,
});
const rows = Array.from({ length: 120 }, (_, n) => row(n));
const keys = (ids: RowId[]) => ids.map(id => id.key);
const review = (reviewed: RowId[], merge_error: string | null = null): AiReview => ({
  model: 'anthropic/claude-fixture', merge_model: merge_error ? 'anthropic/claude-merger' : null, merge_error, rows: reviewed,
  preview: { job: null, changes: [], failures: [] }, findings: reviewed.map(id => ({ id, category: 'style' as const, changed: false })), switches: [],
});

type Sent = { rows: RowId[]; queue: RowId[]; approval: string | null };
/** A desk over `rows` whose native review answers each request with `answer`. */
function desk(answer: (sent: Sent, emit: (event: { approval: string }) => void) => AiReview) {
  const sent: Sent[] = [];
  const client = {
    kind: 'native',
    async call(command: string, args: Sent, onEvent?: (event: { approval: string }) => void) {
      if (command === 'review_rows') return rows;
      if (command === 'review_batches') return [];
      if (command === 'review_ai') {
        sent.push(args);
        return answer(args, event => onEvent?.(event));
      }
      throw new Error(`unexpected ${command}`);
    },
  } as unknown as DesktopClient;
  const d = new ReviewDesk(client, 'job-1');
  d.aiSeen = new SvelteSet<string>();
  return { desk: d, sent };
}

test('a row too large for any request is left out alone, and the queue goes on after it', async () => {
  let first = true;
  const { desk: d, sent } = desk(({ rows: asked }) => {
    if (first) { first = false; throw tooLarge; }
    return review(asked.slice(0, 30));
  });
  await d.reload();
  d.requestAI();
  expect(d.aiNext).toHaveLength(96);

  await d.reviewAI('anthropic/claude-fixture');
  // One request: no smaller retry, which could only fail the same way.
  expect(sent).toHaveLength(1);
  expect(sent[0]!.rows).toHaveLength(96);
  expect(d.aiError).toBe(tooLarge);
  expect(d.aiTooLarge).toBe(true);
  expect([...d.aiSeen]).toEqual([rowKey(rows[0]!.id)]);
  expect([d.aiDone, d.aiTotal]).toEqual([1, 120]);
  expect(d.aiNext[0]?.id.key).toBe('quest.1');

  // The next round starts at the row after it, and the queue it sends starts there too.
  await d.reviewAI('anthropic/claude-fixture');
  expect(keys(sent[1]!.rows)).toEqual(keys(rows.slice(1, 97).map(r => r.id)));
  expect(keys(sent[1]!.queue)).toEqual(keys(rows.slice(1).map(r => r.id)));
  expect([d.aiError, d.aiTooLarge]).toEqual([null, false]);
  expect([d.aiDone, d.aiNext[0]?.id.key]).toEqual([31, 'quest.31']);
});

test('a round counts the rows its run reviewed, not the rows it sent', async () => {
  const during: number[] = [];
  const { desk: d, sent } = desk(({ rows: asked }, emit) => {
    during.push(d.aiAttempted);
    emit({ approval: 'queue-token' });
    return review(asked.slice(0, 24), 'Invalid AI review response: expected value at line 1 column 1');
  });
  await d.reload();
  d.requestAI();
  await d.reviewAI('anthropic/claude-fixture');
  // While the run goes, the rows sent; then the rows it took.
  expect(during).toEqual([96]);
  expect(d.aiAttempted).toBe(24);
  expect(d.aiResult?.merge_error).toStartWith('Invalid AI review response');
  expect([d.aiDone, d.aiNext[0]?.id.key]).toEqual([24, 'quest.24']);
  // The queue's approval rides along with the next round.
  await d.reviewAI('anthropic/claude-fixture');
  expect(sent.map(s => s.approval)).toEqual([null, 'queue-token']);
});

test('what a delivery left behind opens alone and picked, even while the rows still load', async () => {
  const { desk: d } = desk(() => review([]));
  d.filters = new SvelteSet();
  // The pane that opens asks for the rows too: both wait for one read.
  const opening = d.ensureLoaded();
  const gone: RowId = { file: 'mods/gone.jar!/a.json', key: 'a', source_digest: 'x' };
  await d.showWithheld([rows[3]!.id, gone, rows[8]!.id]);
  await opening;
  expect(d.loaded).toBe(true);
  expect(keys(d.filtered.map(r => r.id))).toEqual(['quest.3', 'quest.8']);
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
  await d.retranslate([rows[0]!, rows[1]!]);
  expect(during).toBe('openai/gpt-6-luna');
  expect(d.retranslating).toBeNull();
  expect(d.draft).toBe(preview);
  expect(d.draftSwitched).toBe('openai/gpt-6-luna');
  // Another draft, or none, no longer came from that run.
  d.clearDraft();
  expect(d.draftSwitched).toBeNull();
});
