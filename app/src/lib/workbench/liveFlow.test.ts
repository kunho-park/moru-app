import { afterEach, expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import { flowCopy, problemText } from './flowCopy';
import { donePrimaryAction, planUseLine, workRecoveryAction } from './flowView';
import type { AiConnection, DesktopClient, DropEvent, Job, JobAi, JobEvent, JobsEvent, MapWayOption, Order, Quote, RunResult, Scan, Scope, Settings } from './ipc';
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

// After each, not before: the other files run in this process and would read what is left.
afterEach(() => stored.clear());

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
  // It goes in again, and the finished job says so where it is.
  send({ event: 'job', job: at('doing', 'waiting') });
  expect([flow.step, flow.done!.place.state]).toEqual(['done', 'doing']);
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

const step = (state: 'off' | 'waiting' | 'doing' | 'done', hold: null | 'game' | 'folder' = null) => ({ state, hold, at_ms: null, error: null });
const read = { rows: 100, read: 100, unread: 0, corrected: {}, redone: 0, names: 9, kept_source: 0 };
const ended: Job = {
  ...job, state: 'completed', now: { state: 'done' }, quality: read, after: { files: step('done'), place: step('done'), share: step('off'), copy: null },
};
const open = { id: { file: 'a.json', key: 'k', source_digest: 'd' }, source_text: 'x', translated_text: null, status: 'failed', errors: [], revision: 0, reviewed: false, changed: false };
const alpha = { id: 'alpha', path: folder, name: 'Alpha', launcher: 'curseforge', version: '1', minecraft_version: '1.20.1', loader: null, icon: null };
const listed = { list_launchers: () => ({ roots: [], instances: [alpha] }), selected_instance: () => ({ ...alpha }) };
const connected = (provider: string, over: Partial<AiConnection> = {}): AiConnection => ({
  provider, kind: 'plan', state: 'ready', account: null, detail: null, models: { fast: `${provider}/a`, strong: `${provider}/b` }, ...over,
});

test('nothing reads the lines of a job that still puts them where they go', async () => {
  const { flow, send, orders } = await opened([running]);
  const reads = () => ['review_rows', 'job_samples', 'job_quote'].flatMap(orders).length;
  flow.openJob(job.id);
  const at = (place: 'waiting' | 'doing' | 'done', share: 'waiting' | 'doing' | 'done') =>
    ({ ...ended, after: { files: step('done'), place: step(place), share: step(share), copy: null } });
  send({ event: 'done', id: job.id, result: { job: at('waiting', 'waiting'), stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  send({ event: 'job', job: at('doing', 'waiting') });
  send({ event: 'job', job: at('done', 'doing') });
  await Bun.sleep(2);
  expect([flow.step, reads()]).toEqual(['done', 0]);
  send({ event: 'job', job: at('done', 'done') });
  await Bun.sleep(2);
  expect(orders('review_rows')).toEqual([{ id: job.id, filter: 'failed' }]);
});

test('leftovers that are translated again go where their own job goes, whatever is open by then', async () => {
  let finish!: () => void;
  const mine: Job = { ...ended, applied: true, publication: { url: 'https://moru.gg/ko/pack/a' } as Job['publication'] };
  const { flow, orders } = await opened([mine, { ...ended, id: 'job-2' }], {
    review_rows: ({ id }) => id === job.id ? [open] : [], retranslate_quote: () => ({ ...quote, cap_usd: 2.6 }),
    review_retranslate: () => new Promise(resolve => { finish = () => resolve({ job: null, changes: [{ id: open.id, before: null, after: '값', revision: 0, issues: [], baseline: null }], failures: [] }); }),
    review_commit: () => ({ id: 1, rows: 1, undone: false }), take_step: ({ id }) => ({ ...ended, id }),
  });
  flow.openJob(job.id);
  await Bun.sleep(2);
  // What a press may spend shows before it.
  expect(flow.done!.retry.cost?.capUsd).toBe(2.6);
  const retrying = flow.retryLeft();
  await Bun.sleep(1);
  expect(flow.done!.retry.running).toEqual({ done: 0, total: null });
  flow.openJob('job-2');
  await Bun.sleep(1);
  expect(flow.done!.retry).toEqual({ cost: null, running: null, fixed: null, problem: null });
  finish();
  await retrying;
  expect(orders('review_retranslate')[0]!.price).toEqual({ capUsd: 2.6, unpriced: false });
  expect(orders('take_step').map(({ id, step }) => [id, step])).toEqual([[job.id, 'place'], [job.id, 'share']]);
  expect(flow.done!.retry.fixed).toBeNull();
});

test('a price that cannot be told is said beside the button, and pressing it asks again', async () => {
  let gone = true;
  const priced = () => { if (gone) throw new Error('ai-missing: no'); return quote; };
  const { flow, orders } = await opened([{ ...ended, quality: { ...read, read: 10 }, crew: { ...crew, depth: 'flagged' } }], {
    review_rows: () => [open], retranslate_quote: priced, job_quote: priced, review_job: () => running,
  });
  flow.openJob(job.id);
  await Bun.sleep(2);
  expect([flow.done!.retry.problem?.code, flow.done!.review, flow.done!.unread]).toMatchObject(['ai-missing', { cost: null, problem: { code: 'ai-missing' } }, 90]);
  gone = false;
  await flow.retryLeft();
  expect([flow.done!.retry.problem, flow.done!.retry.cost?.capUsd, flow.done!.review?.cost?.capUsd]).toEqual([null, 1.2, 1.2]);
  expect([orders('review_retranslate'), orders('review_job')]).toEqual([[], []]);
  await flow.reviewAll();
  expect([orders('review_job'), flow.step]).toEqual([[{ id: job.id, order: { capUsd: 1.2, unpriced: false } }], 'work']);
});

test('a review its cap cut short goes on with the lines it left, and one from before 2.1 reads them all', async () => {
  const cut = await opened([{ ...ended, quality: { ...read, read: 70, unread: 30 } }]);
  cut.flow.openJob(job.id);
  await Bun.sleep(2);
  expect([cut.flow.done!.older, cut.flow.done!.unread]).toEqual([false, 30]);
  await cut.flow.reviewAll();
  expect([cut.orders('job_quote'), cut.orders('resume_job').length, cut.orders('review_job').length]).toEqual([[{ id: job.id, scope: null, review: false }], 1, 0]);

  const before = await opened([{ ...ended, quality: null }]);
  before.flow.openJob(job.id);
  await Bun.sleep(2);
  expect([before.flow.done!.older, before.orders('job_quote')]).toEqual([true, [{ id: job.id, scope: null, review: true }]]);
});

test('corrected lines go into the game and to the site in one press', async () => {
  const behind: Job = { ...ended, applied: true, publication: { url: 'https://moru.gg/ko/pack/a', changed: true } as Job['publication'] };
  const { flow, orders } = await opened([behind], {
    apply_state: () => ({ applied: { behind: true, language: 'ko_kr', resource_pack: null, datapack: null } }),
    take_step: () => ({ ...behind, publication: { ...behind.publication, changed: false } }),
  });
  flow.openJob(job.id);
  await Bun.sleep(2);
  expect(flow.done!.behind).toEqual({ place: true, share: true });
  await flow.sendFixes();
  expect(orders('take_step')).toEqual([{ id: job.id, step: 'place', gameClosed: false }, { id: job.id, step: 'share', gameClosed: false }]);
});

test('a finished pack offers what it got since then, at its price', async () => {
  const before: Job = { ...ended, instance: { ...alpha }, applied: true };
  const { flow, orders } = await opened([before], { ...listed, job_quote: () => ({ ...quote, lines: 40, cap_usd: 0.2 }) });
  await flow.pickFolder();
  expect(flow.check).toMatchObject({ state: 'nothing', why: 'translated', fresh: { lines: 40, cost: { capUsd: 0.2 } } });
  await flow.translateFresh();
  expect([orders('resume_job'), flow.step]).toEqual([[{ id: job.id, order: { capUsd: 0.2, unpriced: false } }], 'work']);
  // One that only took a translation has nothing of its own to go on with.
  const took = await opened([{ ...before, taken: { pack_id: 'a', url: 'https://moru.gg/ko/pack/a' } }], listed);
  await took.flow.pickFolder();
  expect(took.flow.check).toMatchObject({ state: 'nothing', fresh: null, taken: true });
  expect(took.orders('job_quote')).toEqual([]);
});

test('a pack in the list says what its job waits for and opens that job', async () => {
  const stopped: Job = { ...job, now: { state: 'needs', what: 'sign_in', error: null } };
  const { flow } = await opened([stopped, { ...ended, id: 'job-0' }], listed);
  expect(flow.packs.packs[0]).toMatchObject({ state: 'open', job: { id: job.id, need: 'sign_in' } });
  // One that was given up says so only while nothing else was translated.
  const given: Job = { ...job, state: 'cancelled', now: { state: 'stopped' } };
  expect((await opened([given], listed)).flow.packs.packs[0]).toMatchObject({ state: 'open', job: { status: 'stopped' } });
  expect((await opened([given, { ...ended, id: 'job-0' }], listed)).flow.packs.packs[0]).toMatchObject({ state: 'translated', job: { id: 'job-0' } });
});

test('a pack is never translated into the language it is in', async () => {
  // Picking the other's language takes over its place, and only what works is kept.
  const { flow, wb, orders } = await opened([], { patch_settings: ({ patch }) => ({ ...wb.settings, ...patch as Partial<Settings> }) });
  await flow.pickFolder();
  flow.setLanguages('en_us', 'en_us');
  await Bun.sleep(1);
  expect([wb.pair, orders('patch_settings')]).toEqual([{ source: 'ko_kr', target: 'en_us' }, [{ patch: { target: 'en_us' } }]]);
  flow.setLanguages('en_us', 'en_us');
  expect(wb.pair).toEqual({ source: 'en_us', target: 'ko_kr' });

  // An English window: a pack in Korean says so, and one that says nothing asks.
  const english = (written: string | null) => opened([], {
    pack_language: () => written, scan_selected: args => ({ ...scan, ...args }), patch_settings: () => settings,
    workspace_state: () => ({
      version: '1', jobs: [], selected_folder: null, selected_instance: null, preview: false, web_origin: '', settings: { ...settings, ui_locale: 'en' }, account: null,
    }),
  });
  const korean = await english('ko_kr');
  await korean.flow.pickFolder();
  expect([korean.flow.step, korean.orders('scan_selected')]).toEqual(['start', [{ source: 'ko_kr', target: 'en_us' }]]);
  const silent = await english(null);
  await silent.flow.pickFolder();
  expect([silent.flow.check?.state, silent.orders('scan_selected')]).toEqual(['languages', []]);
  silent.flow.setLanguages('en_us', 'ja_jp');
  await Bun.sleep(1);
  expect([silent.flow.step, silent.orders('scan_selected')]).toEqual(['start', [{ source: 'en_us', target: 'ja_jp' }]]);
});

test('whoever leaves a check is not called back by it', async () => {
  let found!: (scan: Scan) => void;
  const { flow, orders } = await opened([ended], { scan_selected: () => new Promise(resolve => { found = resolve; }) });
  const leaves = [() => flow.go('packs'), () => flow.openJob(job.id)];
  for (const [index, leave] of leaves.entries()) {
    flow.go('packs');
    const picking = flow.pickFolder();
    await Bun.sleep(1);
    expect([flow.step, flow.packs.opening]).toEqual(['check', null]);
    leave();
    const at = flow.step;
    found(scan);
    await picking;
    expect([orders('cancel_scan').length, flow.step]).toEqual([index + 1, at]);
  }
});

test('one sign-in at a time, and only one that went through counts', async () => {
  const waits: ((account: unknown) => void)[] = [];
  const { flow, orders } = await opened([], {
    ai_connections: () => [connected('openai-codex', { state: 'signed_out', models: null })],
    codex_login: () => new Promise(resolve => { waits.push(resolve); }), use_ai: () => settings,
  });
  flow.go('connect');
  const browser = flow.signIn('openai-codex');
  const code = flow.signIn('openai-codex', 'code');
  await Bun.sleep(1);
  const [first, second] = orders('codex_login');
  expect([orders('codex_cancel'), first!.device, second!.device]).toEqual([[{ attemptId: first!.attemptId }], false, true]);
  // The app answers the first one late: nothing comes of it.
  waits[0]!({ state: 'signing_in', email: null, plan: null, unsaved: false });
  await browser;
  expect(flow.connect.signIn).toMatchObject({ step: 'opening' });
  waits[1]!({ state: 'signed_out', email: null, plan: null, unsaved: false });
  await code;
  expect([flow.connect.signIn?.step, flow.step, orders('use_ai')]).toEqual(['cancelled', 'connect', []]);
});

test('what did not work with one AI is gone once another is picked', async () => {
  const ollama = connected('ollama', { kind: 'local' });
  const { flow } = await opened([], {
    ai_connections: () => [ollama], set_provider_key: () => { throw new Error('key-refused: HTTP 401'); }, use_ai: () => settings,
  });
  flow.go('connect');
  await flow.saveKey('openrouter', 'wrong');
  expect(flow.connect.trying).toMatchObject({ provider: 'openrouter', how: 'key', problem: { code: 'key-refused' } });
  flow.cancelSignIn();
  expect(flow.connect.trying).toBeNull();
  await flow.saveKey('openrouter', 'wrong');
  await flow.useAi('ollama');
  expect([flow.connect.trying, flow.step]).toEqual([null, 'packs']);
});

test('signing in again shows how it goes on the job, and leaves its models alone', async () => {
  let answer!: (account: unknown) => void;
  let refuse!: (error: Error) => void;
  const codex: Job = { ...job, crew: { ...crew, translate: 'openai-codex/gpt' }, now: { state: 'needs', what: 'sign_in', error: null } };
  const { flow, orders } = await opened([codex], { codex_login: () => new Promise((resolve, reject) => { answer = resolve; refuse = reject; }) });
  flow.openJob(job.id);
  let fixing = flow.fix();
  await Bun.sleep(1);
  expect(flow.work!.signIn?.step).toBe('opening');
  refuse(new Error('signin-timed-out: No answer came back.'));
  await fixing;
  expect([flow.step, flow.work!.signIn]).toMatchObject(['work', { step: 'failed', cause: 'timed-out' }]);
  fixing = flow.fix();
  await Bun.sleep(1);
  answer({ state: 'connected', email: null, plan: null, unsaved: false });
  await fixing;
  expect([flow.step, flow.work!.signIn, orders('use_ai')]).toEqual(['work', null, []]);
});

test('a limit that an unknown price cannot keep holds the start back', async () => {
  const unpriced = { ...quote, expected_usd: null, cap_usd: null, unpriced: 'custom/mine' };
  const { flow, orders } = await opened([], {
    scan_selected: () => ({ ...scan, offers: [{ ...scan.offers[0]!, quote: unpriced }] }),
    workspace_state: () => ({
      version: '1', jobs: [], selected_folder: null, selected_instance: null, preview: false, web_origin: '',
      settings: { ...settings, translation: { ...settings.translation, budget_usd: 5 } }, account: null,
    }),
  });
  await flow.pickFolder();
  expect(flow.start).toMatchObject({ blocked: 'limit_unpriced', limitUsd: 5 });
  await flow.begin();
  expect(orders('start_job')).toEqual([]);
});

test('other models count the price again, wherever they were chosen', async () => {
  const { flow, wb, orders } = await opened([], { scope_preview: () => ({
    scope: {}, files: 3, entries: 120, existing: 20, pending: 100, left_out: { files: 0, lines: 0 }, previous: null,
    offers: [{ ...scan.offers[0]!, quote: { ...quote, cap_usd: 9 } }],
  }) });
  await flow.pickFolder();
  expect(wb.took({ ...settings, theme: 'dark' })).toBe(false);
  expect(orders('scope_preview')).toEqual([]);
  expect(wb.took({ ...settings, translate_model: 'anthropic/other' })).toBe(true);
  await Bun.sleep(2);
  expect([orders('scope_preview').length, flow.start?.offers?.[0]?.cost.capUsd]).toEqual([1, 9]);
});

test('an estimate never goes past what the limit leaves', async () => {
  const { flow } = await opened([], { scan_selected: () => ({ ...scan, offers: [{ ...scan.offers[0]!, quote: { ...quote, expected_usd: 5, cap_usd: 1 } }] }) });
  await flow.pickFolder();
  expect(flow.start!.offers![0]!.cost.usd).toEqual([1, 1]);
});

test('a finished job that is read once more counts from the start again', async () => {
  const { flow, run, send } = await opened([running]);
  flow.openJob(job.id);
  run({ event: 'job', job: running, control_id: 'c' });
  run({ event: 'stage', stage: 'translate', done: 100, total: 100 });
  send({ event: 'done', id: job.id, result: { job: ended, stats: { usage: job.usage }, unsupported_files: [] } as unknown as RunResult });
  run({ event: 'job', job: { ...running, again: true }, control_id: 'c2' });
  run({ event: 'stage', stage: 'review', done: 1, total: 20 });
  expect([flow.step, flow.work!.stages.map(({ id }) => id)]).toEqual(['work', ['review', 'redo', 'place', 'share']]);
  expect(flow.work!.job.progress).toBeLessThan(0.2);
});

test('what goes wrong shows on the screen it is about, or on whichever is open', async () => {
  let refuse!: (error: Error) => void;
  const { flow, wb } = await opened([ended, { ...ended, id: 'job-2' }], {
    take_step: () => new Promise((_, reject) => { refuse = reject; }), delete_jobs: () => { throw new Error('applied: Undo it first.'); },
    export_map: () => { throw new Error('disk-full: no'); },
  });
  flow.openJob(job.id);
  const here = flow.place();
  await Bun.sleep(1);
  refuse(new Error('apply: options.txt'));
  await here;
  expect([flow.done!.problem?.code, wb.notice]).toEqual(['apply', null]);
  const elsewhere = flow.place();
  await Bun.sleep(1);
  flow.openJob('job-2');
  refuse(new Error('apply: options.txt'));
  await elsewhere;
  expect([flow.done!.problem, wb.notice?.detail]).toEqual([null, 'apply: options.txt']);
  expect([await flow.saveZip(), flow.done!.problem?.code]).toEqual([false, 'disk-full']);
});

test('what could not be read of a map is listed before it is translated', async () => {
  const lang = 'resources.zip!/assets/story/lang/en_us.json';
  const map = {
    name: 'Ruins', release: '1.20.1', regions: 1, chunks: 4, sources: { signs: 3 }, left: [],
    unreadable: { compressions: {}, damaged_chunks: 0, files: [lang, 'datapacks/story.zip'] },
  };
  const { flow } = await opened([], { choose_map: () => folder, scan_selected: () => ({ ...scan, unsupported: ['datapacks/story.zip'], map }) });
  await flow.pickMap(true);
  expect(flow.start?.unreadable).toEqual(['datapacks/story.zip', lang]);
});

test('until a target is picked, packs are translated into the language of the window', async () => {
  const { wb } = await opened([], { patch_settings: ({ patch }) => ({ ...wb.settings, ...patch as Partial<Settings> }) });
  expect(wb.pair.target).toBe('ko_kr');
  await wb.setLanguage('ja');
  expect([wb.locale, wb.pair.target]).toEqual(['ja', 'ja_jp']);
  await wb.saveSettingsPatch({ target: 'de_de' });
  wb.target = 'de_de';
  await wb.setLanguage('en');
  expect([wb.locale, wb.pair.target]).toEqual(['en', 'de_de']);
});

test('a map with wall pictures reports their count on start and shows the pictures stage only when a run reads them', async () => {
  const instance = { name: 'Summit', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true };
  const map = { name: 'Summit', release: '1.21.4', regions: 1, chunks: 4, sources: {}, unreadable: { compressions: {}, damaged_chunks: 0, files: [] }, left: [] };
  const { flow, run } = await opened([], {
    choose_map: () => folder,
    selected_instance: () => instance,
    scan_selected: () => ({ ...scan, entries: 0, existing: 0, pending: 0, map, pictures: 11 }),
    start_job: () => ({ ...job, is_map: true }),
  });
  await flow.pickMap(false);
  expect([flow.step, flow.start?.pictures, flow.start?.blocked]).toEqual(['start', 11, null]);

  await flow.begin();
  run({ event: 'job', job: { ...running, is_map: true }, control_id: 'c' });
  expect(flow.work?.stages.map(s => s.id)).not.toContain('pictures');

  run({ event: 'stage', stage: 'pictures', done: 0, total: 11 });
  run({ event: 'batch_started', request_id: 1, file: 'level.dat!/pictures', key: 'wall0', entries: 1, stage: 'pictures', samples: [] });
  expect(flow.work?.stages[0]).toEqual({ id: 'pictures', state: 'doing', done: 0, total: 11 });
  expect(flow.work?.at).toBe('pictures');
  expect(flow.work?.crew.pictures).toBe(1);

  run({ event: 'stage', stage: 'pictures', done: 11, total: 11 });
  run({ event: 'stage', stage: 'brief', done: 0, total: 1 });
  expect(flow.work?.stages[0]).toEqual({ id: 'pictures', state: 'done', done: 11, total: 11 });
  expect(flow.work?.job.progress).toBeCloseTo(0.04, 2);
});

test('a finished map or modpack with translated pictures keeps After.pictures and loads one preview via picture', async () => {
  const picRow = {
    id: { file: 'level.dat!/pictures', key: 'wall2.0_text', source_digest: 'p0' },
    source_text: 'LEVEL 1', translated_text: '레벨 1', status: 'passed', errors: [], revision: 1, reviewed: true, changed: false,
  };
  const drawn = {
    width: 512, height: 128, about: 'level banner',
    before: 'data:image/png;base64,before', after: 'data:image/png;base64,after', left: [], coarse: true,
  };
  const mapDone: Job = {
    ...ended,
    is_map: true,
    after: {
      files: step('off'), place: step('done'), share: step('off'),
      copy: { directory: '/saves/Summit 한글패치', path: '/saves/Summit 한글패치', zip: false, behind: false },
      pictures: 8,
      pack_rows: 664,
    },
  };
  const { flow, orders } = await opened([mapDone], {
    review_rows: ({ filter }) => filter === 'all' ? [picRow] : [],
    picture: () => drawn,
    export_map_pack: () => ({ directory: '/out', path: '/out/Summit.zip', translated: 664, of: 664, withheld: { rows: [], files: [] }, open_error: null }),
  });
  flow.openJob(job.id);
  await Bun.sleep(5);
  expect(flow.done?.pictures).toBe(8);
  expect(flow.done?.picture).toEqual(drawn);
  expect(flow.done?.packOnly).toEqual({ covered: 664, total: 664, full: true });
  expect(orders('picture')).toEqual([{ id: job.id, picture: 'wall2' }]);
  expect(await flow.savePack()).toBe(true);
  expect(orders('export_map_pack')).toEqual([{ id: job.id }]);
});

test('a map exposes pack-vs-copy ways on start, updates prices on switch, and offers expanding a pack-only job to a map copy', async () => {
  const instance = { name: 'Frostspire', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true };
  const map = { name: 'Frostspire', release: '1.21.4', regions: 6, chunks: 2410, sources: { resources: 871, functions: 32, signs: 3 }, unreadable: { compressions: {}, damaged_chunks: 0, files: [] }, left: [] };
  const ways = [
    { way: 'pack' as const, lines: 871, stays: { functions: 32, signs: 3 }, blocked: null },
    { way: 'copy' as const, lines: 906, stays: {}, blocked: null },
  ];
  const { flow, orders } = await opened([], {
    choose_map: () => folder,
    selected_instance: () => instance,
    scan_selected: () => ({ ...scan, entries: 871, existing: 0, pending: 871, map, scope: { way: 'pack' }, ways }),
    scope_preview: ({ scope }: Record<string, unknown>) => ({
      scope, files: 4, entries: 906, existing: 0, pending: 906, left_out: { files: 0, lines: 0 }, previous: null,
      offers: [{ ...scan.offers[0]!, quote: { ...quote, lines: 906, expected_usd: 0.03, cap_usd: 0.05 } }],
      ways,
    }),
    start_job: ({ order }: Record<string, unknown>) => ({ ...running, is_map: true, scope: (order as { scope?: Scope }).scope ?? null }),
  });

  await flow.pickMap(true);
  expect([flow.step, flow.start?.scope.way, flow.start?.ways?.length, flow.start?.lines]).toEqual(['start', 'pack', 2, 871]);

  await flow.setScope({});
  expect([flow.start?.scope.way, flow.start?.lines, flow.start?.offers?.[0]?.cost.capUsd]).toEqual([undefined, 906, 0.05]);
  expect(orders('scope_preview')).toEqual([{ source: 'en_us', target: 'ko_kr', scope: {}, shared: null }]);

  await flow.setScope({ way: 'pack' });
  await flow.begin();
  expect(orders('start_job')[0]).toMatchObject({ order: { scope: { way: 'pack' } } });

  const packDone: Job = {
    ...ended,
    id: 'job-pack-done',
    is_map: true,
    scope: { way: 'pack' },
    after: {
      files: step('off'), place: step('done'), share: step('off'),
      copy: { directory: '/out/Frostspire-ko.zip', path: '/out/Frostspire-ko.zip', zip: true, way: 'pack', behind: false },
      pictures: 0,
    },
  };
  const doneFlow = await opened([packDone], {
    job_scope: () => ({ scope: { way: 'pack' }, units: [], left_out: { files: 2, lines: 35 }, pending: 0, ways }),
    job_quote: ({ scope }: Record<string, unknown>) => ({
      ...quote, lines: (scope as Scope | null)?.way === 'pack' ? 0 : 35, expected_usd: 0.004, cap_usd: 0.006,
    }),
    resume_job: () => ({ ...running, id: packDone.id, is_map: true, scope: {} }),
  });
  doneFlow.flow.openJob(packDone.id);
  await Bun.sleep(5);
  expect(doneFlow.flow.done?.job.way).toBe('pack');
  expect(doneFlow.flow.done?.packOnly).toBeNull();
  expect(doneFlow.flow.done?.expandMap).toMatchObject({ lines: 35, stays: { functions: 32, signs: 3 } });
  expect(doneFlow.flow.done?.expandMap?.cost?.capUsd).toBe(0.006);

  await doneFlow.flow.expandToCopy();
  expect(doneFlow.orders('resume_job')).toEqual([{ id: packDone.id, order: { scope: {}, capUsd: 0.006, unpriced: false } }]);
});

test('choosing or clearing a map resource pack rescans the map, surfaces errors, and relocates a missing pack on a job', async () => {
  const instance = { name: 'Frostspire', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true };
  let pack: { name: string; chosen: boolean; fits: boolean } | null = null;
  let scanCount = 0;
  const { flow, orders } = await opened([], {
    choose_map: () => folder,
    selected_instance: () => instance,
    scan_selected: () => {
      scanCount++;
      const ways = pack
        ? [{ way: 'pack' as const, lines: 871, stays: {}, blocked: null }, { way: 'copy' as const, lines: 871, stays: {}, blocked: null }]
        : [{ way: 'pack' as const, lines: 0, stays: { signs: 10 }, blocked: 'pack-empty' as const }, { way: 'copy' as const, lines: 10, stays: {}, blocked: null }];
      return {
        ...scan, entries: pack ? 871 : 10, existing: 0, pending: pack ? 871 : 10,
        scope: pack ? { way: 'pack' } : {}, ways,
        map: { name: 'Frostspire', release: '1.21.4', regions: 1, chunks: 4, sources: {}, unreadable: { compressions: {}, damaged_chunks: 0, files: [] }, left: [], pack },
      };
    },
    choose_map_pack: ({ zip }: Record<string, unknown>) => {
      if (zip === false) throw new Error('map-pack-invalid: missing pack.mcmeta');
      pack = { name: 'Frostspire-RP.zip', chosen: true, fits: false };
      return pack;
    },
    clear_map_pack: () => { pack = null; return null; },
  });

  await flow.pickMap(true);
  expect([scanCount, flow.start?.map?.pack, flow.start?.lines]).toEqual([1, null, 10]);

  await flow.chooseMapPack(false);
  expect([scanCount, flow.start?.problem?.code]).toEqual([1, 'map-pack-invalid']);

  await flow.chooseMapPack(true);
  expect([scanCount, flow.start?.problem, flow.start?.map?.pack, flow.start?.lines, flow.start?.scope.way]).toEqual([
    2, null, { name: 'Frostspire-RP.zip', chosen: true, fits: false }, 871, 'pack',
  ]);
  expect(orders('choose_map_pack')).toEqual([{ zip: false }, { zip: true }]);

  await flow.clearMapPack();
  expect([scanCount, flow.start?.map?.pack, flow.start?.lines]).toEqual([3, null, 10]);
  expect(orders('clear_map_pack')).toEqual([{}]);

  // A job standing still on a missing chosen resource pack relocates via relocate_job.
  const stuckPackJob: Job = {
    ...job, id: 'job-pack-gone', is_map: true, state: 'paused',
    now: { state: 'needs', what: 'map_pack', error: 'map-pack-gone: missing' },
  };
  const stuck = await opened([stuckPackJob], {
    relocate_job: () => ({ ...running, id: stuckPackJob.id, is_map: true }),
  });
  stuck.flow.openJob(stuckPackJob.id);
  expect(stuck.flow.work?.need).toMatchObject({ what: 'map_pack', fix: 'find_pack' });
  await stuck.flow.fix();
  expect(stuck.orders('relocate_job')).toEqual([{ id: stuckPackJob.id }]);
});

test('dropping a resource pack onto an open map attaches and rescans it; other drops fall back to open_dropped', async () => {
  const mapInstance = { name: 'Summit', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true };
  const otherInstance = { name: 'Trail', version: '1.0', minecraft_version: '1.21.1', loader: 'Fabric', icon: null };
  let pack: { name: string; chosen: boolean; fits: boolean } | null = null;
  let current: 'map' | 'other' = 'map';
  let scans = 0;
  const { flow, orders, drag } = await opened([], {
    choose_map: () => { current = 'map'; return '/maps/Summit'; },
    selected_instance: () => current === 'map' ? mapInstance : otherInstance,
    scan_selected: () => {
      scans++;
      if (current === 'other') return { ...scan, folder: '/packs/Trail', pending: 50 };
      return {
        ...scan, folder: '/maps/Summit', pending: pack ? 400 : 20,
        map: { name: 'Summit', release: '1.21.4', regions: 1, chunks: 2, sources: {}, unreadable: { compressions: {}, damaged_chunks: 0, files: [] }, left: [], pack },
      };
    },
    choose_dropped_map_pack: ({ token }: Record<string, unknown>) => {
      if (token === 'bad-pack') throw new Error('map-pack-invalid: no pack.mcmeta');
      if (token === 'rp-zip') {
        pack = { name: 'Summit-RP.zip', chosen: true, fits: true };
        return pack;
      }
      return null;
    },
    open_dropped: () => { current = 'other'; return '/packs/Trail'; },
  });

  await flow.pickMap(true);
  expect([flow.step, flow.start?.map?.pack, scans]).toEqual(['start', null, 1]);

  // Invalid resource pack stays on Start and shows the error.
  drag({ event: 'dropped', token: 'bad-pack' });
  await Bun.sleep(10);
  expect([flow.step, flow.start?.problem?.code, orders('open_dropped').length]).toEqual(['start', 'map-pack-invalid', 0]);

  // Valid resource pack attaches and rescans the open map without calling open_dropped.
  drag({ event: 'dropped', token: 'rp-zip' });
  await Bun.sleep(10);
  expect([flow.step, flow.start?.problem, flow.start?.map?.pack?.name, flow.start?.lines, scans, orders('open_dropped').length]).toEqual([
    'start', null, 'Summit-RP.zip', 400, 2, 0,
  ]);

  // Dropping something else returns null from choose_dropped_map_pack and falls through to open_dropped.
  drag({ event: 'dropped', token: 'other-modpack' });
  await Bun.sleep(10);
  expect([flow.step, flow.start?.pack.name, orders('open_dropped')]).toEqual(['start', 'Trail', [{ token: 'other-modpack' }]]);
  expect(orders('choose_dropped_map_pack')).toEqual([{ token: 'bad-pack' }, { token: 'rp-zip' }, { token: 'other-modpack' }]);
});

test('ScopePreview ways update both map way cards when toggling a kind', async () => {
  const instance = { name: 'Eldoria', version: null, minecraft_version: '1.21.4', loader: null, icon: null, map: true };
  const map = { name: 'Eldoria', release: '1.21.4', regions: 2, chunks: 8, sources: {}, unreadable: { compressions: {}, damaged_chunks: 0, files: [] }, left: [] };
  const initialWays: MapWayOption[] = [
    { way: 'pack', lines: 480, stays: { signs: 41, pictures: 11 }, blocked: null },
    { way: 'copy', lines: 664, stays: {}, blocked: null },
  ];
  const updatedWays: MapWayOption[] = [
    { way: 'pack', lines: 480, stays: { signs: 41 }, blocked: null },
    { way: 'copy', lines: 630, stays: {}, blocked: null },
  ];
  const { flow } = await opened([], {
    choose_map: () => folder,
    selected_instance: () => instance,
    scan_selected: () => ({ ...scan, pending: 664, pictures: 11, map, ways: initialWays }),
    scope_preview: ({ scope }: Record<string, unknown>) => ({
      scope, files: 4, entries: 630, existing: 0, pending: 630, left_out: { files: 1, lines: 34 }, previous: null,
      offers: scan.offers, ways: updatedWays,
    }),
  });
  await flow.pickMap(false);
  expect(flow.start?.ways).toEqual(initialWays);
  await flow.setScope({ kinds: ['pictures'] });
  expect(flow.start?.ways).toEqual(updatedWays);
});

test('pictures no model could read are told and read on a press', async () => {
  const unread: Job = { ...ended, pictures_unread: 3 };
  const { flow, orders } = await opened([unread], { job_quote: () => ({ ...quote, lines: 0, cap_usd: 0.4, sees: true }) });
  flow.openJob(unread.id);
  await Bun.sleep(1);
  expect(flow.done?.picturesUnread).toMatchObject({ count: 3, sees: true, problem: null });
  await flow.readPictures();
  expect(orders('resume_job')).toEqual([{ id: unread.id, order: { capUsd: 0.4, unpriced: false } }]);

  // Nothing is said where all of them were read, and an AI that can't see is named as the reason.
  const read = await opened([ended]);
  read.flow.openJob(ended.id);
  await Bun.sleep(1);
  expect(read.flow.done?.picturesUnread).toBeNull();
  const blind = await opened([unread], { job_quote: () => ({ ...quote, sees: false }) });
  blind.flow.openJob(unread.id);
  await Bun.sleep(1);
  expect(blind.flow.done?.picturesUnread?.sees).toBe(false);
});

test('an AI that cannot see says so before the start', async () => {
  const offers = scan.offers!.map(offer => ({ ...offer, quote: { ...offer.quote, sees: false } }));
  const { flow } = await opened([], { scan_selected: () => ({ ...scan, pictures: 11, offers }) });
  await flow.pickFolder();
  expect(flow.start?.offers?.every(offer => offer.blind)).toBe(true);
});

test('switching the picture reader saves settings, recounts, and stops suggesting', async () => {
  let saved = { ...settings, pictures_model: '' };
  const initialOffers = scan.offers!.map(offer => ({
    ...offer,
    pictures: 'openai-codex/gpt-6-luna',
    better_reader: 'openai-codex/gpt-6-sol',
  }));
  const { flow, wb, orders } = await opened([], {
    scan_selected: () => ({ ...scan, pictures: 11, offers: initialOffers }),
    patch_settings: ({ patch }: Record<string, unknown>) => {
      saved = { ...saved, ...(patch as Partial<Settings>) };
      return saved;
    },
    scope_preview: ({ scope }: Record<string, unknown>) => ({
      scope, files: scan.files, entries: scan.entries, existing: scan.existing, pending: scan.pending,
      left_out: scan.left_out, previous: null,
      offers: scan.offers!.map(offer => ({
        ...offer,
        pictures: saved.pictures_model || 'openai-codex/gpt-6-luna',
        better_reader: saved.pictures_model ? null : 'openai-codex/gpt-6-sol',
        quote: { ...offer.quote, expected_usd: 0.7, cap_usd: 1.5, minutes: [5, 9] as [number, number] },
      })),
    }),
  });
  await flow.pickFolder();
  expect(flow.start?.offers?.[0]?.models.pictures).toBe('openai-codex/gpt-6-luna');
  expect(flow.start?.offers?.[0]?.betterReader).toBe('openai-codex/gpt-6-sol');

  await flow.setPicturesModel('openai-codex/gpt-6-sol');

  expect(orders('patch_settings')).toEqual([{ patch: { pictures_model: 'openai-codex/gpt-6-sol' } }]);
  expect(wb.settings?.pictures_model).toBe('openai-codex/gpt-6-sol');
  expect(orders('scope_preview').length).toBe(1);
  expect(flow.start?.offers?.[0]?.models.pictures).toBe('openai-codex/gpt-6-sol');
  expect(flow.start?.offers?.[0]?.betterReader).toBeUndefined();
  expect(flow.start?.offers?.[0]?.cost.capUsd).toBe(1.5);
});

test('a blind offer with a better reader on the same account can switch straight to a seeing reader', async () => {
  let saved = { ...settings, pictures_model: '' };
  const blindOffers = scan.offers!.map(offer => ({
    ...offer,
    quote: { ...offer.quote, sees: false },
    better_reader: 'anthropic/claude-sonnet-5-5',
  }));
  const { flow, wb } = await opened([], {
    scan_selected: () => ({ ...scan, pictures: 11, offers: blindOffers }),
    patch_settings: ({ patch }: Record<string, unknown>) => {
      saved = { ...saved, ...(patch as Partial<Settings>) };
      return saved;
    },
    scope_preview: ({ scope }: Record<string, unknown>) => ({
      scope, files: scan.files, entries: scan.entries, existing: scan.existing, pending: scan.pending,
      left_out: scan.left_out, previous: null,
      offers: scan.offers!.map(offer => ({
        ...offer,
        quote: { ...offer.quote, sees: Boolean(saved.pictures_model) },
        pictures: saved.pictures_model || undefined,
        better_reader: saved.pictures_model ? null : 'anthropic/claude-sonnet-5-5',
      })),
    }),
  });
  await flow.pickFolder();
  expect(flow.start?.offers?.[0]?.blind).toBe(true);
  expect(flow.start?.offers?.[0]?.betterReader).toBe('anthropic/claude-sonnet-5-5');

  await flow.setPicturesModel('anthropic/claude-sonnet-5-5');
  expect(wb.settings?.pictures_model).toBe('anthropic/claude-sonnet-5-5');
  expect(flow.start?.offers?.[0]?.blind).toBeUndefined();
  expect(flow.start?.offers?.[0]?.models.pictures).toBe('anthropic/claude-sonnet-5-5');
  expect(flow.start?.offers?.[0]?.betterReader).toBeUndefined();
});
