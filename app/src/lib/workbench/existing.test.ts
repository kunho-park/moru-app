import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, ExistingTranslation, Job, Scan, Settings } from './ipc';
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
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media }),
  // 그래도 번역 focuses the start row once it renders.
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');
const { ExistingLookup } = await import('./existing.svelte');

const folder = '/packs/FTB Evolution';
const found: ExistingTranslation = {
  pack_id: 'exact', version: '1.11.0', modpack_version: '1.11.0', target: 'ko_kr', url: 'https://moru.gg/ko/pack/exact',
  exact: true, lock: 'https://moru.gg/api/packs/exact/lock', files: 2, downloads: 1234,
};
const scan: Scan = {
  folder, source: 'en_us', target: 'ko_kr', files: 12, entries: 340, existing: 0, pending: 340, unsupported: [], manual_review: [], offers: [],
  minecraft_version: '1.21.1',
};
const settings: Settings = {
  lead_model: '', translate_model: 'ollama/translator', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true, custom_server: '', compact_short_batches: true, translation: { ...translationDefaults }, auto_upload: true,
  report_errors: true, report_untranslatable: true, propose_terms: true, check_existing: true, share_mods: true, ui_locale: 'ko',
};

type Call = { command: string; args: unknown };
function client(answer: () => Promise<ExistingTranslation | null>, calls: Call[]): DesktopClient {
  return {
    kind: 'native',
    call: (command: string, args: unknown) => {
      calls.push({ command, args });
      if (command === 'scan_selected') return Promise.resolve(scan);
      if (command === 'existing_translation') return answer();
      if (command === 'open_existing') return Promise.resolve(null);
      if (command === 'publish_job') return Promise.resolve({ url: 'https://moru.gg/ko/pack/mine', pack_id: 'mine' });
      return Promise.reject(new Error(`unexpected ${command}`));
    },
  } as unknown as DesktopClient;
}

function workbench(answer: () => Promise<ExistingTranslation | null>, patch: Partial<Settings> = {}) {
  const calls: Call[] = [];
  const wb = new WorkbenchState(client(answer, calls));
  wb.connection = 'connected';
  wb.settings = { ...settings, ...patch };
  wb.webOrigin = 'https://moru.gg';
  wb.folder = folder;
  const asked = () => calls.filter(call => call.command === 'existing_translation').map(call => call.args);
  return { wb, calls, asked };
}

test('a checked pack asks moru.gg once, and its translation stands in for the start row until 그래도 번역', async () => {
  const { wb, asked } = workbench(async () => found);
  expect(await wb.scanSelected()).toBe(true);
  expect(asked()).toEqual([{ folder, target: 'ko_kr' }]);
  expect(wb.existing.offer(wb.folder, wb.pair.target)).toEqual(found);

  // A second check of the same pack and language reuses the answer.
  expect(await wb.scanSelected()).toBe(true);
  expect(asked()).toHaveLength(1);

  wb.translateAnyway();
  expect(wb.existing.offer(wb.folder, wb.pair.target)).toBeNull();
  // Another language is its own question.
  expect(wb.existing.offer(wb.folder, 'ja_jp')).toBeNull();
});

test('turned off, for the tutorial pack or without a site, moru.gg is never asked', async () => {
  for (const setup of [
    (wb: InstanceType<typeof WorkbenchState>) => { wb.settings = { ...settings, check_existing: false }; },
    (wb: InstanceType<typeof WorkbenchState>) => { wb.example = true; },
    (wb: InstanceType<typeof WorkbenchState>) => { wb.webOrigin = null; },
  ]) {
    const { wb, asked } = workbench(async () => found);
    setup(wb);
    expect(await wb.scanSelected()).toBe(true);
    expect(asked()).toEqual([]);
    expect(wb.existing.offer(wb.folder, wb.pair.target)).toBeNull();
  }
});

test('a lookup that fails shows nothing, says nothing, and the next check asks again', async () => {
  let fail = true;
  const { wb, asked } = workbench(async () => {
    if (fail) throw new Error('moru.gg did not answer in time.');
    return found;
  });
  expect(await wb.scanSelected()).toBe(true);
  expect(wb.notice).toBeNull();
  expect(wb.existing.offer(wb.folder, wb.pair.target)).toBeNull();
  fail = false;
  expect(await wb.scanSelected()).toBe(true);
  expect(asked()).toHaveLength(2);
  expect(wb.existing.offer(wb.folder, wb.pair.target)).toEqual(found);
});

test('an answer later than the check stays hidden until the pack is checked again', async () => {
  const calls: Call[] = [];
  const answer = Promise.withResolvers<ExistingTranslation | null>();
  const lookup = new ExistingLookup(client(() => answer.promise, calls));
  lookup.ask(folder, 'ko_kr');
  lookup.ask(folder, 'ko_kr');
  // No grace: the check shows its start row while the answer is still out.
  await lookup.settle(folder, 'ko_kr', 0);
  expect(lookup.offer(folder, 'ko_kr')).toBeNull();
  answer.resolve(found);
  await answer.promise;
  // Never under the pointer of a start row already shown.
  expect(lookup.offer(folder, 'ko_kr')).toBeNull();
  await lookup.settle(folder, 'ko_kr', 0);
  expect(lookup.offer(folder, 'ko_kr')).toEqual(found);
  expect(calls).toHaveLength(1);
});

test('받기 opens the page the backend checked, by pack id', async () => {
  const calls: Call[] = [];
  const lookup = new ExistingLookup(client(async () => found, calls));
  await lookup.open(found);
  expect(calls).toEqual([{ command: 'open_existing', args: { packId: 'exact', url: 'https://moru.gg/ko/pack/exact' } }]);
});

test('a publication of the pack, or 새 번역, asks moru.gg afresh', async () => {
  let answer: ExistingTranslation | null = null;
  const { wb, asked } = workbench(async () => answer);
  await wb.scanSelected();
  answer = found;
  // Answered for the session: published meanwhile, still nothing shown.
  await wb.scanSelected();
  expect(asked()).toHaveLength(1);
  expect(wb.existing.offer(folder, 'ko_kr')).toBeNull();

  const job: Job = {
    id: 'mine', modpack: folder, display_name: null, instance: null, can_open_instance: false, export_directory: null,
    export_automatic: false, source: 'en_us', target: 'ko_kr', model: 'ollama/translator', reasoning_effort: null, max_concurrent: 15,
    state: 'completed', pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
    api_price_known: false, is_example: false, is_mock: false, auto_publish: false, publication: null, now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false,
    created_ms: 1, updated_ms: 2,
  };
  wb.jobs = [job];
  wb.keep({ ...job, publication: { url: 'https://moru.gg/ko/pack/mine', pack_id: 'mine' } });
  await wb.scanSelected();
  expect(asked()).toHaveLength(2);
  expect(wb.existing.offer(folder, 'ko_kr')).toEqual(found);

  wb.translateAnyway();
  wb.newJob();
  wb.folder = folder;
  await wb.scanSelected();
  expect(asked()).toHaveLength(3);
  // 새 번역 also brings back a card declined before.
  expect(wb.existing.offer(folder, 'ko_kr')).toEqual(found);
});

test('an answer asked before a publication is dropped', async () => {
  const calls: Call[] = [];
  const stale = Promise.withResolvers<ExistingTranslation | null>();
  const lookup = new ExistingLookup(client(() => stale.promise, calls));
  lookup.ask(folder, 'ko_kr');
  lookup.published(folder, 'ko_kr');
  stale.resolve(null);
  await stale.promise;
  await lookup.settle(folder, 'ko_kr', 0);
  // Not cached: the next check asks again.
  lookup.ask(folder, 'ko_kr');
  expect(calls.filter(call => call.command === 'existing_translation')).toHaveLength(2);
});

test('publishing any instance asks afresh for every pack in that language, keeping dismissals elsewhere', async () => {
  const calls: Call[] = [];
  let answer: ExistingTranslation | null = null;
  const lookup = new ExistingLookup(client(async () => answer, calls));
  const newer = '/packs/FTB Evolution 1.11.0';
  const older = '/packs/FTB Evolution 1.10.0';
  const elsewhere = '/packs/Other';
  const check = async () => {
    for (const [path, target] of [[newer, 'ko_kr'], [elsewhere, 'ko_kr'], [newer, 'ja_jp']] as const) {
      lookup.ask(path, target);
      await lookup.settle(path, target);
    }
  };
  await check();
  lookup.decline(elsewhere, 'ko_kr');
  answer = { ...found, exact: false, modpack_version: '1.10.0' };
  // The 1.10.0 instance's job was published in Korean.
  lookup.published(older, 'ko_kr');
  await check();
  const asked = calls.filter(call => call.command === 'existing_translation').map(call => call.args);
  // Korean is asked again for both packs; Japanese keeps its answer.
  expect(asked).toEqual([
    { folder: newer, target: 'ko_kr' }, { folder: elsewhere, target: 'ko_kr' }, { folder: newer, target: 'ja_jp' },
    { folder: newer, target: 'ko_kr' }, { folder: elsewhere, target: 'ko_kr' },
  ]);
  expect(lookup.offer(newer, 'ko_kr')).toEqual(answer);
  expect(lookup.offer(newer, 'ja_jp')).toBeNull();
  // A card dismissed for another pack stays dismissed.
  expect(lookup.offer(elsewhere, 'ko_kr')).toBeNull();
});

test("the chat tool's answer is the card's: one cache", async () => {
  const calls: Call[] = [];
  let fail = false;
  const lookup = new ExistingLookup(client(async () => {
    if (fail) throw new Error('moru.gg did not answer in time.');
    return found;
  }, calls));
  expect(await lookup.fetch(folder, 'ko_kr')).toEqual(found);
  // Opening the draft afterwards shows the card at once, without asking again.
  lookup.ask(folder, 'ko_kr');
  await lookup.settle(folder, 'ko_kr', 0);
  expect(lookup.offer(folder, 'ko_kr')).toEqual(found);
  expect(calls.filter(call => call.command === 'existing_translation')).toHaveLength(1);
  // A failed chat lookup says why and leaves the card as it was.
  fail = true;
  await expect(lookup.fetch(folder, 'ko_kr')).rejects.toThrow('moru.gg did not answer in time.');
  expect(lookup.offer(folder, 'ko_kr')).toEqual(found);
});
