import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, ExportResult, Job, Publication, ReviewRow, Withheld } from './ipc';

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
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');

const job: Job = {
  id: 'job-1', modpack: '/packs/Alpha', display_name: 'Alpha', instance: null, can_open_instance: false,
  export_directory: null, export_automatic: false, source: 'en_us', target: 'ko_kr', model: 'ollama/translator',
  reasoning_effort: null, max_concurrent: 15, state: 'completed', pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
  api_price_known: false, is_example: false, is_mock: false, auto_publish: false, publication: null,
  now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false, created_ms: 1, updated_ms: 2,
};
const row = (n: number): ReviewRow => ({
  id: { file: 'mods/ad_astra.jar!/entries/the_moon.json', key: `pages[${n}].text`, source_digest: `d${n}` },
  source_text: `Page ${n}`, translated_text: `${n}쪽`, status: n === 1 ? 'failed' : 'passed',
  errors: n === 1 ? ['markup $(item) dropped (1x); it must appear exactly as in the source'] : [],
  revision: 0, reviewed: false, changed: false,
});
const rows = [0, 1, 2].map(row);
const withheld: Withheld = { rows: [{ id: rows[1]!.id, status: 'failed', reasons: rows[1]!.errors }], files: [] };
const nothing: Withheld = { rows: [], files: [] };
const exported = (left: Withheld): ExportResult => ({ directory: '/out/Alpha 한글패치', files: ['a.zip'], withheld: left });

function workbench(replies: Record<string, () => unknown>) {
  const client = {
    kind: 'native',
    call: async (command: string) => {
      if (command === 'workspace_state') return { jobs: [job] };
      if (command === 'review_rows') return rows;
      if (command === 'review_batches') return [];
      if (command === 'review_ai_saved') return null;
      const reply = replies[command];
      if (!reply) throw new Error(`unexpected ${command}`);
      return reply();
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.jobs = [job];
  return wb;
}

test('the rows an export left out open in review alone, and the next export replaces the list', async () => {
  let rebuilt: ExportResult | null = null;
  const wb = workbench({ export_job: () => exported(withheld), refresh_export: () => rebuilt, delete_jobs: () => ({ deleted: ['job-1'], refused: [] }) });
  wb.showJob('job-1');
  expect(wb.exportWithheld('job-1')).toBeNull();
  await wb.exportFiles('job-1', { bilingual: false, per_mod: true });
  expect(wb.exportWithheld('job-1')).toEqual(withheld);

  await wb.reviewWithheld('job-1', wb.exportWithheld('job-1')!);
  expect(wb.pane).toBe('review');
  expect(wb.reviewDesk?.filtered.map(item => item.id.key)).toEqual(['pages[1].text']);

  // The fixed row is in the rebuilt export: nothing is left to list.
  rebuilt = exported(nothing);
  await wb.refreshExport('job-1');
  expect(wb.exportWithheld('job-1')).toEqual(nothing);
  await wb.deleteJobs(['job-1']);
  expect(wb.exportWithheld('job-1')).toBeNull();
});

test('an export that could not be rebuilt says why and what to do', async () => {
  const detail = '/data/jobs/job-1/exports: disk full';
  const wb = workbench({ refresh_export: () => { throw detail; } });
  wb.jobId = 'job-1';
  await wb.refreshExport('job-1');
  expect(wb.notice).toEqual({ title: 'error', cause: '디스크 공간이 모자라요. 공간을 비운 뒤 다시 시도해 주세요.', detail });
});

test('what an upload left out stays listed once the mod packs have gone up too', async () => {
  const receipt = { url: 'https://moru.gg/ko/pack/1', pack_id: '1' };
  const shared: Publication = { ...receipt, mods: { shared: 3, skipped: 0, failed: 0 } };
  const wb = workbench({
    refresh_export: () => null, check_existing: () => null, propose_terms: () => null,
    publish_job: () => ({ ...receipt, sharing: true, withheld }), await_mod_share: () => shared,
  });
  await wb.publish(job);
  for (let turn = 0; turn < 50 && wb.jobs[0]?.publication?.sharing; turn++) await Promise.resolve();
  expect(wb.jobs[0]?.publication).toEqual({ ...shared, withheld });
});
