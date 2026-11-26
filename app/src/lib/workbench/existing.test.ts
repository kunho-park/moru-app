import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, ExistingTranslation, Scan, Settings } from './ipc';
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
  folder, source: 'en_us', target: 'ko_kr', files: 12, entries: 340, existing: 0, pending: 340, unsupported: [], manual_review: [],
  minecraft_version: '1.21.1',
};
const settings: Settings = {
  lead_model: '', translate_model: 'ollama/translator', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], compact_short_batches: true, translation: { ...translationDefaults }, auto_upload: true,
  report_errors: true, report_untranslatable: true, check_existing: true, ui_locale: 'ko',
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
