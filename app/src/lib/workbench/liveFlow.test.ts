import { beforeEach, expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import { flowCopy, problemText } from './flowCopy';
import { donePrimaryAction, planUseLine, workRecoveryAction } from './flowView';
import type { AiConnection, DesktopClient, DropEvent, Job, JobAi, JobEvent, JobsEvent, Order, Quote, RunResult, Scan, Settings } from './ipc';
import { translationDefaults } from './translationDefaults';

// Compile runes modules (`*.svelte.ts`) so the real flow runs here.
plugin({
  name: 'svelte-live-flow',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
const stored = new Map<string, string>();
const media = { matches: false, addEventListener() {}, removeEventListener() {} };
Object.assign(globalThis, {
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media, setTimeout, clearTimeout }),
  document: globalThis.document ?? { querySelector: () => null },
  localStorage: { getItem: (key: string) => stored.get(key) ?? null, setItem: (key: string, value: string) => { stored.set(key, value); } },
});
// Dynamic: the compile plugin above must be registered before these modules load.
const { WorkbenchState } = await import('./state.svelte');
const { LiveFlow, problemOf } = await import('./flow.svelte');

const folder = '/packs/Alpha';
const model = 'anthropic/fixture';
const crew = { translate: model, terms: model, review: model, merge: model, depth: 'full' } as const;
const settings: Settings = {
  lead_model: '', translate_model: model, review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true,
  custom_server: '', compact_short_batches: true, translation: { ...translationDefaults, reuse_previous: false }, auto_upload: true,
  check_existing: false, report_errors: false, report_untranslatable: false, propose_terms: false, share_mods: false, ui_locale: 'ko',
};
const quote: Quote = { lines: 100, pays: 'money', expected_usd: 0.5, cap_usd: 1.2, spent_usd: 0, unpriced: null, minutes: [4, 8], asks_first: false };
const scan: Scan = {
  folder, source: 'en_us', target: 'ko_kr', files: 3, entries: 120, existing: 20, pending: 100, unsupported: [], manual_review: [],
  offers: [{ preset: 'quick', ...crew, quote, slow: null }], minecraft_version: '1.21.1', units: [], scope: {}, left_out: { files: 0, lines: 0 },
};
const job: Job = {
  id: 'job-1', modpack: folder, display_name: null, instance: null, can_open_instance: true, export_directory: null, export_automatic: true,
  source: 'en_us', target: 'ko_kr', model, reasoning_effort: null, max_concurrent: 4, state: 'paused', pause: null,
  usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 }, api_price_known: true, is_example: false, is_mock: false,
  auto_publish: true, publication: null, now: { state: 'queued' }, goes_on: true, crew, over_usd: null, quality: null, after: null, taken: null,
  apply: true, applied: false, created_ms: 1, updated_ms: 2,
};

beforeEach(() => stored.clear());

async function opened(jobs: Job[] = [], answers: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  let send!: (event: JobsEvent) => void;
  let drag!: (event: DropEvent) => void;
  const client = {
    kind: 'native',
    async call(command: string, args: Record<string, unknown>, onEvent?: (event: never) => void) {
      calls.push({ command, args });
      if (answers[command]) return answers[command](args);
      switch (command) {
        case 'workspace_state': return {
          version: '1', jobs, selected_folder: null, selected_instance: null, preview: false, web_origin: 'https://moru.gg', settings,
          account: null, runs_without_window: false, takes_drops: true,
        };
        case 'watch_jobs': send = onEvent as typeof send; return new Promise(() => {});
        case 'watch_drops': drag = onEvent as typeof drag; return null;
        case 'choose_folder': return folder;
        case 'scan_selected': return scan;
        case 'start_job': case 'resume_job': return job;
        case 'job_quote': return { ...quote, cap_usd: 3, spent_usd: 1 };
        case 'list_launchers': return { roots: [], instances: [] };
        case 'ai_connections': case 'review_rows': return [];
        default: return null;
      }
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  const flow = new LiveFlow(wb);
  await wb.initialize();
  flow.ready();
  const run = (message: JobEvent) => send({ event: 'run', id: job.id, message });
  return { flow, wb, send: (event: JobsEvent) => send(event), drag: (event: DropEvent) => drag(event), run, orders: (command: string) => calls.filter(call => call.command === command).map(call => call.args) };
}
const running: Job = { ...job, state: 'running', now: { state: 'running' } };

test('one press sends what showed, and the screen follows the job to its end', async () => {
  const { flow, run, send, orders } = await opened();
  await flow.pickFolder();
  // The person's usual preset comes to the same as the one below it, which is offered.
  expect([flow.step, flow.start?.chosen, flow.start?.lines, flow.start?.blocked]).toEqual(['start', 'quick', 100, null]);
  flow.setShare(false);
  await flow.begin();
  expect(orders('start_job')).toEqual([{ source: 'en_us', target: 'ko_kr', order: {
    preset: 'quick', apply: true, share: false, slow: false, scope: {}, capUsd: 1.2, unpriced: false,
  } }]);
  expect([flow.step, flow.work?.job.status]).toEqual(['work', 'queued']);

  run({ event: 'job', job: running, control_id: 'c' });
  expect([flow.work?.starting, flow.work?.job.status]).toEqual([true, 'running']);
  run({ event: 'batch_started', request_id: 1, file: 'a.json', key: 'k', entries: 5, stage: 'translate',
    samples: [{ key: 'k', source: 'Gather {{COLOR1}}{{ARG}} logs{{RESET}} and{{BR}}rest.' }] });
  expect(flow.work?.reading.map(line => line.source)).toEqual(['Gather … logs and rest.']);
  run({ event: 'stage', stage: 'translate', done: 40, total: 100 });
  run({ event: 'corrected', file: 'a.json', key: 'k', source: 'Ore', before: '광물', after: '광석', category: 'terminology', reason: null });
  expect(flow.work).toMatchObject({ starting: false, at: 'translate', crew: { translate: 1 }, fixes: 1, job: { lines: { done: 40, total: 100 } } });
  expect(flow.work?.live[0]).toMatchObject({ kind: 'fix', before: '광물', text: '광석' });

  const done: Job = { ...job, state: 'completed', now: { state: 'done' }, quality: { rows: 100, read: 100, unread: 0, corrected: { terminology: 1 }, redone: 0, names: 9, kept_source: 2 } };
  send({ event: 'done', id: job.id, result: { job: done, stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  expect([flow.step, flow.done?.quality, flow.done?.job.progress]).toEqual(['done', { lines: 100, reviewed: 100, corrected: 1, terms: 9, left: 2 }, 1]);
});

test('how far a job is never goes back, whether it stops, starts over or asks for a term', async () => {
  const { flow, run } = await opened([running]);
  flow.openJob(job.id);
  const seen: number[] = [];
  const at = (message: JobEvent) => { run(message); seen.push(flow.work?.job.progress ?? 0); };
  at({ event: 'job', job: running, control_id: 'c' });
  at({ event: 'stage', stage: 'terms', done: 10, total: 10 });
  at({ event: 'stage', stage: 'translate', done: 60, total: 100 });
  at({ event: 'batch_started', request_id: 1, file: 'a.json', key: 'k', entries: 1, stage: 'terms', samples: [] });
  at({ event: 'job', job: running, control_id: 'c2' });
  at({ event: 'stage', stage: 'brief', done: 0, total: 1 });
  at({ event: 'stage', stage: 'translate', done: 55, total: 100 });
  at({ event: 'stage', stage: 'review', done: 1, total: 20 });
  expect(seen).toEqual(seen.toSorted((a, b) => a - b));
  expect(flow.work?.at).toBe('review');
});

test('a window opened again shows how far the job was', async () => {
  const before = await opened([running]);
  before.run({ event: 'job', job: running, control_id: 'c' });
  before.run({ event: 'stage', stage: 'translate', done: 60, total: 100 });
  const { flow } = await opened([running]);
  flow.openJob(job.id);
  expect(flow.work?.job).toMatchObject({ progress: before.flow.past[0]?.progress, lines: { done: 60, total: 100 } });
  expect(flow.work?.job.progress).toBeGreaterThan(0.3);
});

test('a job that needs a word shows its price, and going on agrees to that price alone', async () => {
  const needs: Job = { ...job, now: { state: 'needs', what: 'approval', error: null } };
  const { flow, orders } = await opened([needs]);
  flow.openJob(job.id);
  await Promise.resolve();
  await Promise.resolve();
  expect(flow.work).toMatchObject({ need: { what: 'approval', fix: 'see_price' }, rest: { lines: 100, cost: { capUsd: 3 } } });
  await flow.fix();
  expect(orders('resume_job')).toEqual([{ id: job.id, order: { capUsd: 3, unpriced: false } }]);
});

test('another AI goes on with the same job at the price that showed with it', async () => {
  const waits: Job = { ...job, now: { state: 'waiting', why: 'limit', at_ms: Date.now() + 60_000, sure: true, error: null } };
  const other = (provider: string, kind: AiConnection['kind'], of: Partial<Quote>): JobAi => ({
    provider, kind, state: 'ready', account: null, detail: null, models: { fast: `${provider}/a`, strong: `${provider}/b` },
    crew: { ...crew, translate: `${provider}/a` }, quote: { ...quote, lines: 60, ...of },
  });
  const { flow, orders } = await opened([waits], {
    job_ais: () => [other('openrouter', 'key', { cap_usd: 0.7 }), other('claude-code', 'plan', { pays: 'plan', expected_usd: null, cap_usd: null })],
  });
  flow.openJob(job.id);
  await Bun.sleep(0);
  // The one that costs nothing more comes first, and is the only one a single button may start.
  expect(flow.work?.others.map(({ ai, cost }) => [ai.provider, cost.payer.kind, cost.capUsd])).toEqual([['claude-code', 'plan', null], ['openrouter', 'key', 0.7]]);
  expect(workRecoveryAction(flow.work!, 'ko', flowCopy('ko'))).toMatchObject({ kind: 'resume-other', provider: 'claude-code' });
  await flow.resumeWith('openrouter');
  expect(orders('resume_job')).toEqual([{ id: job.id, order: { ai: 'openrouter', capUsd: 0.7, unpriced: false } }]);
  expect(flow.work).toMatchObject({ job: { status: 'queued' }, others: [] });
});

test('a job that was given up goes on, and shows a price first only when nobody agreed to one', async () => {
  let shown = false;
  const { flow, orders } = await opened([{ ...job, state: 'cancelled', now: { state: 'stopped' } }], {
    resume_job: ({ order }) => {
      if ((order as { capUsd?: number }).capUsd === undefined) throw new Error('price-unseen: The price of this run was not shown yet.');
      shown = true;
      return job;
    },
  });
  flow.openJob(job.id);
  expect([flow.step, workRecoveryAction(flow.work!, 'ko', flowCopy('ko')).kind]).toEqual(['work', 'resume']);
  await flow.resume();
  expect([flow.work?.rest?.cost.capUsd, flow.work?.problem, shown]).toEqual([3, null, false]);
  await flow.resume();
  expect([orders('resume_job').length, flow.work?.job.status]).toEqual([2, 'queued']);
});

test('a stopped job goes on by itself with an AI that bills nobody, and shows what any other one costs', async () => {
  const stopped: Job = { ...job, now: { state: 'needs', what: 'sign_in', error: null } };
  const goesOn = async (kind: AiConnection['kind']) => {
    const ai: AiConnection = { provider: 'claude-code', kind, state: 'ready', account: 'Acme', detail: null, models: { fast: 'claude-code/haiku', strong: 'claude-code/sonnet' } };
    const { flow, orders } = await opened([stopped], {
      ai_connections: () => [ai], use_ai: () => ({ ...settings, translate_model: 'claude-code/sonnet' }),
      job_ais: () => [{ ...ai, crew: { ...crew, translate: 'claude-code/sonnet' }, quote: { ...quote, pays: kind === 'plan' ? 'plan' : 'money' } }],
    });
    flow.openJob(job.id);
    await flow.fix();
    await flow.useAi('claude-code');
    return [orders('resume_job').length, flow.work?.others.map(other => other.cost.payer.kind)];
  };
  expect(await goesOn('plan')).toEqual([1, []]);
  // An organization gets the bill, and nobody saw what it comes to yet.
  expect(await goesOn('key')).toEqual([0, ['organization']]);
});

test('a start keeps its switches as the usual ones, and nothing saved later turns them back', async () => {
  let kept: Settings = settings;
  const { flow, wb, orders } = await opened([], {
    start_job: ({ order }) => {
      const { share, apply } = order as Order;
      kept = { ...kept, auto_upload: share ?? kept.auto_upload, auto_apply: apply ?? kept.auto_apply };
      return job;
    },
    patch_settings: ({ patch }) => { kept = { ...kept, ...patch as Partial<Settings> }; return kept; },
  });
  await flow.pickFolder();
  flow.setShare(false);
  await flow.begin();
  await wb.saveSettingsPatch({ target: 'ja_jp' });
  expect([kept.auto_upload, wb.settings?.auto_upload]).toEqual([false, false]);
  expect(orders('patch_settings')).toEqual([{ patch: {} }, { patch: { target: 'ja_jp' } }]);
});

test('the first screen follows what is switched off in the settings after it was opened', async () => {
  const { flow, wb } = await opened([], { patch_settings: ({ patch }) => ({ ...wb.settings, ...patch as Partial<Settings> }) });
  await flow.pickFolder();
  flow.setApply(false);
  expect([flow.start?.apply, flow.start?.share]).toEqual([false, true]);
  await wb.saveSettingsPatch({ auto_upload: false });
  expect([flow.start?.apply, flow.start?.share]).toEqual([false, false]);
});

test('reading a finished job over says nothing of where it goes', async () => {
  const finished: Job = { ...job, state: 'completed', now: { state: 'done' }, auto_publish: false, apply: false };
  const { flow, orders } = await opened([finished], { review_job: () => ({ ...finished, state: 'running', now: { state: 'queued' } }) });
  flow.openJob(job.id);
  await Bun.sleep(1);
  await flow.reviewAll();
  expect(orders('review_job')).toEqual([{ id: job.id, order: { capUsd: 3, unpriced: false } }]);
});

test('taking a translation out again under the words that ask for it says the game is closed', async () => {
  const finished: Job = { ...job, state: 'completed', now: { state: 'done' }, applied: true };
  const { flow, orders } = await opened([finished], { undo_apply: ({ gameClosed }) => ({ status: gameClosed ? 'undone' : 'unknown', kept: 0 }) });
  flow.openJob(job.id);
  await flow.takeOut();
  expect(flow.done?.problem?.code).toBe('game-unsure');
  await flow.takeOut();
  expect(orders('undo_apply').map(({ gameClosed }) => gameClosed)).toEqual([false, true]);
  expect(flow.done?.problem).toBeNull();
});

test('a map that moru.gg has is taken as it is, or only its other lines are translated', async () => {
  const instance = { name: 'Ruins', version: null, minecraft_version: '1.20.1', loader: null, icon: null, map: true };
  const shared = { id: 'ruins-1', name: 'Ruins', version: '1.2', url: 'https://moru.gg/ko/map/ruins', exact: false, lines: 80, of: 100, author: null, downloads: 3 };
  const looks = { ...settings, check_existing: true };
  const answers = {
    workspace_state: () => ({
      version: '1', jobs: [], selected_folder: null, selected_instance: null, preview: false, web_origin: 'https://moru.gg', settings: looks,
      account: null, runs_without_window: false,
    }),
    choose_map: () => folder, selected_instance: () => instance, shared_map: () => shared,
    scope_preview: ({ shared: kept }: Record<string, unknown>) => ({
      scope: {}, files: 1, entries: 100, existing: 0, pending: 100, left_out: { files: 0, lines: 0 }, offers: scan.offers,
      previous: kept ? { reused: 80, translate: 20, sources: [{ kind: 'site', rows: 80 }] } : null,
    }),
    take_map: () => ({
      ...job, state: 'completed', is_map: true, now: { state: 'done' }, taken: { pack_id: 'ruins-1', url: shared.url },
      after: { files: { state: 'off', hold: null, at_ms: null, error: null }, place: { state: 'done', hold: null, at_ms: null, error: null },
        share: { state: 'off', hold: null, at_ms: null, error: null }, copy: { directory: '/packs/Alpha 한글패치', path: '/packs/Alpha 한글패치', zip: false } },
    }),
  };
  const taking = await opened([], answers);
  await taking.flow.pickMap(false);
  expect([taking.flow.step, taking.flow.check]).toMatchObject(['check', { state: 'shared_map', shared: { lines: 80, of: 100 } }]);
  await taking.flow.takeShared();
  expect(taking.orders('take_map')).toEqual([{ id: 'ruins-1', url: shared.url, source: 'en_us', target: 'ko_kr' }]);
  expect([taking.flow.step, taking.flow.done?.takenFrom, donePrimaryAction(taking.flow.done!, 'ko', flowCopy('ko')).kind]).toEqual(['done', shared.url, 'open-map-folder']);

  const rest = await opened([], answers);
  await rest.flow.pickMap(false);
  await rest.flow.translateRest();
  expect([rest.flow.step, rest.flow.start?.lines, rest.flow.start?.kept, rest.flow.start?.share]).toEqual(['start', 20, 80, true]);
  await rest.flow.begin();
  expect(rest.orders('start_job')[0]).toMatchObject({ order: { keep: 'ruins-1', apply: true, share: true } });
  // Translating all of it anew keeps nothing.
  const anew = await opened([], answers);
  await anew.flow.pickMap(false);
  anew.flow.translateAnyway();
  await anew.flow.begin();
  expect((anew.orders('start_job')[0]!.order as { keep?: string }).keep).toBeUndefined();
});

test('a job shows what it found out, and a finished one its lines, its share of the plan and why some stayed', async () => {
  const brief = {
    about: 'A fallen kingdom.', told: '무너진 왕국 이야기예요.', rules: [],
    voices: [{ who: 'Guide', name: '안내인', how: 'Calm 해요체', tone: '차분한 해요체' }, { who: 'Nobody', how: 'Plain' }],
  };
  const facts = { brief, names: [{ source: 'Ember Core', target: '잔불 코어' }], decided: 12 };
  const sample = { kind: 'quests', file: 'a.snbt', key: 'q', source: 'Wake the blade.', text: '검을 깨우세요.', corrected: false };
  const open = (key: string, error: string) => ({
    id: { file: 'a.snbt', key, source_digest: key }, source_text: 'x', translated_text: null, status: 'failed', errors: [error], revision: 0, reviewed: false, changed: false,
  });
  const { flow, run, send } = await opened([running], {
    job_facts: () => facts, job_samples: () => [sample],
    review_rows: () => [open('a', 'text is too long here (34, at most 32); shorten it'), open('b', 'Model quota exhausted: later')],
  });
  flow.openJob(job.id);
  run({ event: 'job', job: running, control_id: 'c' });
  await Bun.sleep(5);
  // What is meant for the models stays out of it.
  expect(flow.work!.brief).toEqual({ about: '무너진 왕국 이야기예요.', voices: [{ who: '안내인', how: '차분한 해요체' }] });
  const asks = (term: string, decided?: string) => run({ event: 'term_message', message: {
    id: 1, at_ms: 1, from: { kind: 'terms' }, to: { kind: 'channel' }, kind: decided ? 'answer' : 'question', term, decided, rows: 3, ledger: 1,
  } });
  asks('Pale King');
  expect(flow.work).toMatchObject({ terms: [{ source: 'Pale King', target: null, rows: 3 }, { source: 'Ember Core', target: '잔불 코어', rows: 0 }], decided: 12 });
  run({ event: 'named', source: 'Pale King', target: '창백한 왕', before: null, why: '유령 왕', rows: 9 });
  run({ event: 'named', source: 'Ember Core', target: '잔불 핵', before: '잔불 코어', why: null, rows: 14 });
  expect(flow.work).toMatchObject({ decided: 13, terms: [
    { source: 'Ember Core', target: '잔불 핵', before: '잔불 코어', rows: 14 }, { source: 'Pale King', target: '창백한 왕', why: '유령 왕', rows: 9 },
  ] });
  run({ event: 'brief', ...brief, told: '다시 쓴 소개예요.' });
  expect(flow.work!.brief!.about).toBe('다시 쓴 소개예요.');
  const done: Job = { ...job, state: 'completed', now: { state: 'done' }, plan_use: [{ provider: 'claude-code', session: 11.6, week: 0.4 }] };
  send({ event: 'done', id: job.id, result: { job: done, stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  await Bun.sleep(5);
  expect(flow.done).toMatchObject({ samples: [sample], left: [{ file: 'a.snbt', lines: 2, kind: 'length' }] });
  expect(planUseLine(flow.done!.planUse, flowCopy('ko'))).toBe('5시간 한도의 12% · 주간 한도의 1%');
});

test('the work is over once the translation is in the game, whatever sharing takes', async () => {
  const { flow, send } = await opened([running]);
  const step = (state: 'waiting' | 'doing' | 'done') => ({ state, hold: null, at_ms: null, error: null });
  const at = (place: 'waiting' | 'doing' | 'done', share: 'waiting' | 'doing'): Job => ({
    ...job, state: 'completed', now: { state: 'done' }, after: { files: step('done'), place: step(place), share: step(share), copy: null },
  });
  const states = () => Object.fromEntries(flow.work!.stages.map(({ id, state }) => [id, state]));
  flow.openJob(job.id);
  send({ event: 'done', id: job.id, result: { job: at('waiting', 'waiting'), stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  expect([flow.step, flow.work!.job.status, flow.done]).toEqual(['work', 'finishing', null]);
  send({ event: 'job', job: at('doing', 'waiting') });
  for (const file of ['resourcepacks/moru.zip', 'options.txt', 'resourcepacks/moru.zip']) send({ event: 'placed', id: job.id, file });
  expect(flow.work).toMatchObject({ at: 'place', finishing: { place: { state: 'doing' }, files: ['resourcepacks/moru.zip', 'options.txt'] } });
  expect(states()).toMatchObject({ translate: 'done', place: 'doing', share: 'todo' });
  send({ event: 'job', job: at('done', 'doing') });
  expect([flow.step, flow.work, flow.done!.share.state]).toEqual(['done', null, 'doing']);
  // It goes in again: what went in before is no news.
  send({ event: 'job', job: at('doing', 'waiting') });
  expect([flow.step, flow.work!.finishing!.files]).toEqual(['work', []]);
});

test('a job asked for from outside comes up over whatever is there', async () => {
  const { flow, send } = await opened([running, { ...job, id: 'job-2', state: 'completed', now: { state: 'done' } }]);
  flow.go('packs');
  send({ event: 'open', id: 'job-2' });
  expect([flow.step, flow.done?.job.id, flow.calls]).toEqual(['done', 'job-2', 1]);
  // One that is gone since changes nothing.
  send({ event: 'open', id: 'gone' });
  expect([flow.step, flow.done?.job.id]).toEqual(['done', 'job-2']);
});

test('what is dropped on the window opens like a pack that was picked', async () => {
  const instance = { name: 'Trail', version: '1.2', minecraft_version: '1.20.1', loader: null, icon: null, zip: { missing_mods: 3 } };
  let refuse = false;
  const { flow, orders, drag: drop } = await opened([], {
    selected_instance: () => instance,
    open_dropped: () => { if (refuse) throw new Error('pack-unknown: no'); return '/data/unpacked/a/Trail'; },
  });
  drop({ event: 'over' });
  expect(flow.dropping).toBe('over');
  drop({ event: 'left' });
  expect(flow.dropping).toBeNull();
  drop({ event: 'dropped', token: 't-1' });
  expect(flow.dropping).toBe('opening');
  await Bun.sleep(5);
  expect([flow.step, flow.dropping, orders('open_dropped')]).toEqual(['start', null, [{ token: 't-1' }]]);
  // There is no game to put it into, and a pack without its mods is not shared as the whole of it.
  expect(flow.start).toMatchObject({ apply: null, share: null, pack: { zip: { missingMods: 3 } } });
  await flow.begin();
  const { order } = orders('start_job')[0] as { order: Order };
  expect(['apply' in order, 'share' in order]).toEqual([false, false]);

  refuse = true;
  flow.go('packs');
  drop({ event: 'dropped', token: 't-2' });
  await Bun.sleep(5);
  expect([flow.step, flow.packs.problem?.code]).toEqual(['packs', 'pack-unknown']);
});

test('a file the site refuses is named in the words of the language', () => {
  const refused = problemOf('refused-program: mods/create.jar');
  for (const [locale, words] of [['ko', '받지 않았어요'], ['en', 'did not take it'], ['ja', '受け付けられませんでした'], ['zh-CN', '未接受']] as const) {
    const text = problemText(refused.code, flowCopy(locale), refused.detail);
    expect(text).toContain('mods/create.jar');
    expect(text).toContain(words);
  }
});

test('a job that ended while the person was elsewhere waits on the first screen until it is opened', async () => {
  const { flow, send } = await opened([running]);
  const done: Job = {
    ...job, state: 'completed', now: { state: 'done' }, updated_ms: Date.now(),
    after: { files: { state: 'done', hold: null, at_ms: null, error: null }, place: { state: 'waiting', hold: 'game', at_ms: null, error: null },
      share: { state: 'doing', hold: null, at_ms: null, error: null }, copy: null },
  };
  send({ event: 'done', id: job.id, result: { job: done, stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  expect([flow.step, flow.packs.pinned.map(card => [card.status, card.unseen])]).toEqual(['packs', [['finishing', true]]]);
  // The game holds the last step: it waits for the person, and nothing is under way.
  send({ event: 'job', job: { ...done, after: { ...done.after!, share: { state: 'done', hold: null, at_ms: null, error: null } } } });
  flow.openJob(job.id);
  expect([flow.done?.job.status, flow.done?.place, flow.packs.pinned]).toEqual(['done', { state: 'waiting', hold: 'game', at: null, problem: null }, []]);
});
