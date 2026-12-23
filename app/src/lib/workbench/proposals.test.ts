import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Job, ProposalUpdate, Publication, Settings } from './ipc';
import { termCopy } from './termCopy';
import { proposalLine } from './termDesk';
import { translationDefaults } from './translationDefaults';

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
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media, setTimeout, clearTimeout }),
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');

const settings: Settings = {
  lead_model: '', translate_model: 'ollama/translator', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true, custom_server: '', compact_short_batches: true, translation: { ...translationDefaults }, auto_upload: true,
  report_errors: true, report_untranslatable: true, propose_terms: true, check_existing: true, share_mods: true, ui_locale: 'ko',
};
// Kept private when it finished: publishing it by hand is what makes its terms go.
const job: Job = {
  id: 'private', modpack: '/packs/private', display_name: 'Private Pack', instance: null, can_open_instance: false,
  export_directory: null, export_automatic: false, source: 'en_us', target: 'ko_kr', model: 'ollama/translator',
  reasoning_effort: null, max_concurrent: 15, state: 'completed', pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
  api_price_known: false, is_example: false, is_mock: false, auto_publish: false, publication: null,
  now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false, term_proposals: null, created_ms: 1, updated_ms: 2,
};
const receipt = { url: 'https://moru.gg/ko/pack/fixture-pack', pack_id: 'fixture-pack' } as Publication;
const update: ProposalUpdate[] = [{ id: 'private', term_proposals: { sent: 2, accepted: 2, waiting: 0 } }];

function workbench(on: boolean) {
  const calls: string[] = [];
  // The send's answer: the state reads it before a test awaiting it resumes.
  const sent = Promise.withResolvers<ProposalUpdate[]>();
  const client = {
    kind: 'native',
    call: (command: string) => {
      calls.push(command);
      if (command === 'publish_job') return Promise.resolve(receipt);
      if (command === 'send_term_proposals') return sent.promise;
      return Promise.reject(new Error(`unexpected ${command}`));
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.webOrigin = 'https://moru.gg';
  wb.settings = { ...settings, propose_terms: on };
  wb.jobs = [job];
  return { wb, calls, sent };
}

test("publishing a private job by hand sends its terms once and shows the job's line", async () => {
  const { wb, calls, sent } = workbench(true);
  await wb.publish(job);
  // The send starts with the publication, not at the next restart or run.
  expect(calls).toEqual(['publish_job', 'send_term_proposals']);
  sent.resolve(update);
  await sent.promise;
  const published = wb.jobs.find(item => item.id === 'private')!;
  expect(published.publication).toEqual(receipt);
  expect(published.term_proposals).toEqual({ sent: 2, accepted: 2, waiting: 0 });
  expect(proposalLine(published.term_proposals, termCopy('ko'), n => wb.number(n))).toBe('용어 제안 2개 · 받아들임 2');
});

test('with proposals off, publishing sends no terms', async () => {
  const { wb, calls } = workbench(false);
  await wb.publish(job);
  expect(calls).toEqual(['publish_job']);
  expect(wb.jobs[0]!.term_proposals).toBeNull();
});
