import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Job, JobDeletion } from './ipc';

// Compile runes modules (`*.svelte.ts`) so the real workbench state runs here.
plugin({
  name: 'svelte-runes',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
const media = { matches: false, addEventListener() {}, removeEventListener() {} };
Object.assign(globalThis, {
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media }),
  // A new translation focuses its first field once it renders.
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');

function job(id: string, state: Job['state']): Job {
  return {
    id, modpack: `/packs/${id}`, display_name: `Pack ${id}`, instance: null, can_open_instance: false,
    export_directory: null, export_automatic: false, source: 'en_us', target: 'ko_kr', model: 'ollama/translator',
    reasoning_effort: null, max_concurrent: 15, state, pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
    api_price_known: false, is_example: false, is_mock: false, auto_publish: false, publication: null,
    now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false, created_ms: 1, updated_ms: 2,
  };
}

function workbench(reply: (ids: string[]) => Promise<JobDeletion>) {
  const calls: string[][] = [];
  const client = {
    kind: 'native',
    call: (command: string, args: { ids: string[] }) => {
      if (command !== 'delete_jobs') return Promise.reject(new Error(`unexpected ${command}`));
      calls.push(args.ids);
      return reply(args.ids);
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.jobs = [job('a', 'paused'), job('b', 'completed'), job('c', 'cancelled')];
  return { wb, calls };
}

test('deleting the open job drops it and what the app kept for it, then opens a new translation', async () => {
  const { wb, calls } = workbench(async ids => ({ deleted: ids, refused: [] }));
  wb.showJob('a');
  wb.publishing.add('b');
  await wb.deleteJobs(['a', 'b']);
  expect(calls).toEqual([['a', 'b']]);
  expect(wb.jobs.map(item => item.id)).toEqual(['c']);
  expect(wb.jobId).toBeNull();
  expect(wb.publishing.has('b')).toBe(false);
  expect(wb.notice).toBeNull();
  expect(wb.deleting).toBe(false);
});

test('jobs the app kept are counted by cause in one notice', async () => {
  const { wb } = workbench(async () => ({
    deleted: ['a'],
    refused: [
      { id: 'b', reason: 'busy' },
      { id: 'c', reason: 'failed', detail: 'Access is denied. (os error 5)' },
      { id: 'gone', reason: 'missing' },
    ],
  }));
  wb.showJob('c');
  await wb.deleteJobs(['a', 'b', 'c', 'gone']);
  expect(wb.jobs.map(item => item.id)).toEqual(['b', 'c']);
  expect(wb.jobId).toBe('c');
  expect(wb.notice).toEqual({
    title: 'error',
    cause: '지우지 못한 작업 2 · 사용 중 1 · 지우기 실패 1',
    detail: 'Pack c: Access is denied. (os error 5)',
  });
});

test('a deleted job whose submitted batches could not be cancelled is named in the notice', async () => {
  const { wb } = workbench(async () => ({
    deleted: ['a', 'b'],
    refused: [],
    remote_left: [{ id: 'a', batches: 2, detail: 'no API key for anthropic' }],
  }));
  await wb.deleteJobs(['a', 'b']);
  expect(wb.jobs.map(item => item.id)).toEqual(['c']);
  expect(wb.notice).toEqual({
    title: 'error',
    cause: '취소 못 한 배치 2',
    detail: 'Pack a: no API key for anthropic',
  });
});

test('declining the native question changes nothing and is not an error', async () => {
  const { wb } = workbench(() => Promise.reject('Cancelled by the user.'));
  wb.showJob('a');
  await wb.deleteJobs(['a']);
  expect(wb.jobs.map(item => item.id)).toEqual(['a', 'b', 'c']);
  expect(wb.jobId).toBe('a');
  expect(wb.notice).toBeNull();

  const { wb: busy } = workbench(() => Promise.reject('Another native dialog is open.'));
  await busy.deleteJobs(['a']);
  expect(busy.notice).toEqual({ title: 'error', detail: 'Another native dialog is open.' });
});

test('a job the app runs counts as running, whether or not its run is followed yet', () => {
  const { wb } = workbench(async ids => ({ deleted: ids, refused: [] }));
  const [a, b, c] = wb.jobs as [Job, Job, Job];
  wb.liveId = 'a';
  expect([wb.jobRunning(a), wb.jobRunning({ ...b, now: { state: 'running' } }), wb.jobRunning(c)]).toEqual([true, true, false]);
});

test('a job whose mod packs are still uploading is left out of choosing until the share ends', () => {
  const { wb } = workbench(async ids => ({ deleted: ids, refused: [] }));
  const receipt = { url: 'https://moru.gg/ko/pack/1', pack_id: '1' };
  const [a, b] = [
    { ...job('a', 'completed'), publication: { ...receipt, sharing: true } },
    { ...job('b', 'completed'), publication: { ...receipt, mods: { shared: 2, skipped: 0, failed: 0 } } },
  ];
  expect([wb.jobDeletable(a), wb.jobDeletable(b)]).toEqual([false, true]);
});

test('a job applied to its instance is left out of choosing and select-all until undo', async () => {
  const applied = { ...job('a', 'completed'), applied: true };
  let inInstance = true;
  const client = {
    kind: 'native',
    call: async (command: string) => {
      if (command === 'delete_jobs') return { deleted: [], refused: [{ id: 'a', reason: 'applied' }] };
      if (command === 'undo_apply') { inInstance = false; return { status: 'undone', kept: 0 }; }
      if (command === 'apply_to_instance') { inInstance = true; return { status: 'applied', applied: null }; }
      if (command === 'apply_state') return { blocked: null, instance: 'Pack a', game: 'closed', language: 'ko_kr', can_enable: true, applied: null, other_job: false };
      throw new Error(`unexpected ${command}`);
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.jobs = [applied, job('b', 'completed')];
  // The group's select-all and the ⋯ delete item take only jobs that may go.
  expect(wb.jobs.filter(item => wb.jobDeletable(item)).map(item => item.id)).toEqual(['b']);
  // The app refuses it all the same, and the notice counts it.
  await wb.deleteJobs(['a']);
  expect(wb.jobs.map(item => item.id)).toEqual(['a', 'b']);
  expect(wb.notice).toEqual({ title: 'error', cause: '지우지 못한 작업 1 · 적용 중 1' });
  // Undo frees it; applying again holds it once more.
  await wb.applies.undo('a');
  expect(inInstance).toBe(false);
  expect(wb.jobs.filter(item => wb.jobDeletable(item)).map(item => item.id)).toEqual(['a', 'b']);
  await wb.applies.apply('a', { language: true });
  expect(wb.jobDeletable(wb.jobs.find(item => item.id === 'a')!)).toBe(false);
});
