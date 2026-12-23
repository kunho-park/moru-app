import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Job, JobsEvent, RunResult, Scan, Scope, ScopePreview, Settings } from './ipc';
import { translationDefaults } from './translationDefaults';

// Compile runes modules (`*.svelte.ts`) so the real workbench state runs here.
plugin({
  name: 'svelte-run-control',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
const media = { matches: false, addEventListener() {}, removeEventListener() {} };
Object.assign(globalThis, {
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media, setTimeout, clearTimeout }),
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');

const folder = '/packs/Alpha';
const settings: Settings = {
  lead_model: '', translate_model: 'anthropic/fixture', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true, custom_server: '', compact_short_batches: true, translation: { ...translationDefaults },
  auto_upload: false, check_existing: false, report_errors: false, report_untranslatable: false, propose_terms: false, share_mods: false, ui_locale: 'ko',
};
const scan: Scan = {
  folder, source: 'en_us', target: 'ko_kr', files: 3, entries: 120, existing: 20, pending: 100, unsupported: [], manual_review: [], offers: [],
  minecraft_version: '1.21.1', units: [], scope: { mods: ['jade'] }, left_out: { files: 1, lines: 5 },
};
const paused: Job = {
  id: 'job-1', modpack: folder, display_name: null, instance: null, can_open_instance: false, export_directory: null, export_automatic: false,
  source: 'en_us', target: 'ko_kr', model: 'anthropic/fixture', reasoning_effort: null, max_concurrent: 4, state: 'paused',
  pause: { reason: 'quota', resume_at_ms: null, detail: '' }, usage: { calls: 3, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
  api_price_known: true, is_example: false, is_mock: false, auto_publish: false, publication: null, now: { state: 'waiting', why: 'limit', at_ms: 900_000, sure: false, error: null }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false,
  created_ms: 1, updated_ms: 2,
};

async function workbench(scopePreview?: (scope: Scope) => Promise<ScopePreview>) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  let send!: (event: JobsEvent) => void;
  let jobs = [paused];
  const client = {
    kind: 'native',
    call(command: string, args: Record<string, unknown>, onEvent?: (event: never) => void) {
      calls.push({ command, args });
      switch (command) {
        case 'workspace_state': return Promise.resolve({
          version: '1', jobs, selected_folder: folder, selected_instance: null, preview: false, web_origin: null, settings, account: null,
          runs_without_window: false,
        });
        case 'watch_jobs': send = onEvent as typeof send; return new Promise(() => {});
        case 'scan_selected': return Promise.resolve(scan);
        case 'scope_preview': return scopePreview!(args.scope as Scope);
        case 'patch_settings': return Promise.resolve({ ...settings, ...args.patch as object });
        case 'start_job': return Promise.resolve({ ...paused, id: 'job-2', now: { state: 'queued' } });
        case 'previous_translation': case 'list_launchers': return Promise.resolve(null);
        default: return Promise.reject(new Error(`unexpected ${command}`));
      }
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  await wb.initialize();
  return { wb, calls, send: (event: JobsEvent) => send(event), keep: (next: Job[]) => { jobs = next; } };
}

const numbers = (scope: Scope, pending: number): ScopePreview => ({
  scope, files: 2, entries: pending + 20, existing: 20, pending, left_out: { files: 2, lines: 100 - pending }, previous: null, offers: [],
});

test('a choice of what to leave out shows at once, and only the last one sets the numbers', async () => {
  const answers: ((preview: ScopePreview) => void)[] = [];
  const { wb, calls } = await workbench(() => new Promise(resolve => { answers.push(resolve); }));
  await wb.scanSelected();
  const check = wb.checkId;
  const first = wb.leaveOut({ mods: ['create'] });
  const second = wb.leaveOut({ kinds: ['books'] });
  expect([wb.checked?.scope, wb.checked?.pending]).toEqual([{ kinds: ['books'] }, 100]);
  answers[1]!(numbers({ kinds: ['books'] }, 60));
  answers[0]!(numbers({ mods: ['create'] }, 10));
  await Promise.all([first, second]);
  expect(wb.checked).toMatchObject({ scope: { kinds: ['books'] }, pending: 60, minecraft_version: '1.21.1' });
  // The same check: the start row keeps what the person set in it.
  expect(wb.checkId).toBe(check);

  // Asked for, it is a job at once, and the conversation is about it.
  wb.thread.text('user', '번역해줘');
  const job = await wb.runTranslation(null, { scope: wb.checked!.scope, capUsd: 1.5 });
  expect(calls.find(call => call.command === 'start_job')?.args).toEqual({ source: 'en_us', target: 'ko_kr', order: { scope: { kinds: ['books'] }, capUsd: 1.5 } });
  expect([wb.jobId, wb.thread.entries.length]).toEqual([job.id, 1]);
});

test('a choice the app cannot count goes back to the one before', async () => {
  const { wb } = await workbench(() => Promise.reject('The pack moved.'));
  await wb.scanSelected();
  await wb.leaveOut({ mods: ['create'] });
  expect(wb.checked).toEqual(scan);
  expect(wb.notice?.detail).toBe('The pack moved.');
});

test('a job the app runs shows without opening anything, and is over when the app says so', async () => {
  const { wb, send } = await workbench();
  // A try that got nothing changes only when the next one is.
  const next: Job['now'] = { state: 'waiting', why: 'limit', at_ms: 2_700_000, sure: true, error: null };
  send({ event: 'job', job: { ...paused, now: next } });
  expect([wb.jobs[0]?.state, wb.jobs[0]?.now, wb.live, wb.runs.size]).toEqual(['paused', next, null, 0]);

  send({ event: 'run', id: paused.id, message: { event: 'job', job: { ...paused, state: 'running', pause: null, now: { state: 'running' } }, control_id: 'control' } });
  send({ event: 'run', id: paused.id, message: { event: 'plan', total: 100, settled: 40 } });
  expect([wb.liveId, wb.live?.controlId, wb.live?.total, wb.jobId]).toEqual([paused.id, 'control', 100, null]);
  expect(wb.jobStatus(wb.jobs[0]!)).toBe('running');

  const result = {
    job: { ...paused, state: 'completed', pause: null, now: { state: 'done' } }, stats: { usage: paused.usage, failed_entries: 0 }, unsupported_files: [],
  } as unknown as RunResult;
  send({ event: 'done', id: paused.id, result });
  expect([wb.live, wb.liveId, wb.jobs[0]?.state, wb.jobId]).toEqual([null, null, 'completed', null]);
  expect(wb.runs.get(paused.id)?.result).toEqual(result);
});

test('switching it off in the settings shows on every job that waits', async () => {
  const { wb, keep } = await workbench();
  const off: Partial<Job> = { goes_on: false, now: { state: 'paused', why: 'quota' } };
  keep([{ ...paused, ...off }]);
  await wb.saveSettingsPatch({ translation: { ...translationDefaults, auto_resume: false } });
  await Promise.resolve();
  await Promise.resolve();
  expect(wb.jobs[0]).toMatchObject(off);
});
