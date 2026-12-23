import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type * as Reactivity from 'svelte/reactivity';
import { rowKey, type AiReview, type AiReviewEnd, type AiReviewEvent, type DesktopClient, type RetranslateEvent, type ReviewPreview, type ReviewRow, type RowId, type Usage } from './ipc';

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
const usage: Usage = { calls: 1, input: 10, output: 5, cache_read: 0, cache_write: 0, cost: 0.01 };
/** A run that suggests a fix for every row it was given. */
const run = (asked: RowId[], failures: ReviewPreview['failures'] = []): AiReview => ({
  model: 'anthropic/claude-fixture', merge_model: null, merge_error: null, rows: asked, switches: [],
  preview: { job: 'stamp', failures, changes: asked.map(id => ({ id, before: 'before', after: `fixed ${id.key}`, revision: 0, issues: [], baseline: null })) },
  findings: asked.map(id => ({ id, category: 'style' as const, changed: true })),
});
type Queue = { rows: RowId[] | null; emit: (event: AiReviewEvent) => void };

/** A desk over `rows` whose native side keeps what `review` finds, as the app does. */
function desk(review: (queue: Queue) => Promise<AiReviewEnd>, listed = rows) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  let kept: AiReview | null = null;
  const client = {
    kind: 'native',
    async call(command: string, args: Record<string, unknown>, onEvent?: (event: AiReviewEvent) => void) {
      calls.push({ command, args });
      switch (command) {
        case 'review_rows': return listed;
        case 'review_batches': return [];
        case 'review_ai_saved': return kept;
        case 'review_ai_dismiss': return kept = null;
        case 'pause_job': case 'cancel_job': return null;
        case 'review_ai': return review({ rows: args.rows as RowId[] | null, emit: event => {
          if (event.event === 'found') kept = event.review;
          onEvent?.(event);
        } });
        default: throw new Error(`unexpected ${command}`);
      }
    },
  } as unknown as DesktopClient;
  return { desk: new ReviewDesk(client, 'job-1'), calls };
}

test('one start goes through every run, and its suggestions add up to one apply', async () => {
  const ids = rows.map(r => r.id);
  const failed = ids.slice(96, 100).map(id => ({ id, errors: ['Invalid AI review response'] }));
  const { desk: d, calls } = desk(async ({ emit }) => {
    emit({ event: 'control', control_id: 'job-1:queue' });
    emit({ event: 'found', review: run(ids.slice(0, 96)) });
    emit({ event: 'progress', done: 96, total: 120, failed: 0, usage });
    expect([d.aiRun?.done, d.aiRun?.total, d.aiRun?.usage?.cost, d.aiApplicable.length]).toEqual([96, 120, 0.01, 96]);
    emit({ event: 'found', review: run(ids.slice(100), failed) });
    emit({ event: 'progress', done: 120, total: 120, failed: 4, usage });
    return { reviewed: 116, failed: 4, left: 0, usage, stopped: null };
  });
  await d.reload();
  d.requestAI();
  expect(d.aiNext).toHaveLength(120);
  await d.reviewAI('anthropic/claude-fixture');
  // Nobody picked rows: the app decides which are left.
  expect(calls.filter(call => call.command === 'review_ai').map(call => call.args.rows)).toEqual([null]);
  expect([d.aiRun, d.aiError, d.aiApplicable.length, d.aiResult?.preview.failures.length]).toEqual([null, null, 116, 4]);
  // Only what got no answer is left for another start.
  expect(d.aiNext.map(r => r.id)).toEqual(failed.map(f => f.id));
});

test('stopping waits for what was sent, a second press does not, and what came is kept', async () => {
  let end!: (result: AiReviewEnd) => void;
  const { desk: d, calls } = desk(({ emit }) => {
    emit({ event: 'control', control_id: 'job-1:queue' });
    emit({ event: 'found', review: run(rows.slice(0, 24).map(r => r.id)) });
    return new Promise(resolve => { end = resolve; });
  });
  await d.reload();
  d.requestAI();
  const reviewed = d.reviewAI('anthropic/claude-fixture');
  await d.stopAI();
  expect(d.aiRun?.stopping).toBe('pause');
  await d.stopAI();
  await d.stopAI();
  expect(calls.filter(call => call.command.endsWith('_job')).map(call => call.command)).toEqual(['pause_job', 'cancel_job']);
  end({ reviewed: 24, failed: 0, left: 96, usage, stopped: null });
  await reviewed;
  expect([d.busy, d.aiEnd?.left, d.aiApplicable.length, d.aiNext.length]).toEqual([null, 96, 24, 96]);

  // Another visit to the job finds them again; dropped, they are gone.
  await d.reload();
  expect(d.aiApplicable).toHaveLength(24);
  await d.dismissAI();
  expect(d.aiApplicable).toHaveLength(0);
});

const nothing = async (): Promise<AiReviewEnd> => ({ reviewed: 0, failed: 0, left: 0, usage, stopped: null });

test('a saved row leaves the queue with its warnings, not with what keeps it out of the pack', async () => {
  const { desk: d } = desk(nothing, rows.slice(0, 4).map((row, n) => ({ ...row, reviewed: n > 1 })));
  await d.reload();
  expect(d.aiNext.map(r => r.id.key)).toEqual(['quest.0', 'quest.1', 'quest.2']);
});

test('what a delivery left behind opens alone and picked, even while the rows still load', async () => {
  const { desk: d } = desk(nothing);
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
