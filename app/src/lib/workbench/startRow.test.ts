import { expect, mock, test } from 'bun:test';
import { plugin } from 'bun';
import { compile, compileModule } from 'svelte/compiler';
import { render } from 'svelte/server';
import type { DesktopClient, Scan, Settings } from './ipc';
import { settingsCopy } from './settingsCopy';
import { translationDefaults } from './translationDefaults';

// Runes modules compile as the app runs them; components render on the server, so the start row's markup is read here.
plugin({
  name: 'svelte-start-row',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
    build.onLoad({ filter: /\.svelte$/ }, async ({ path }) => (
      { contents: compile(await Bun.file(path).text(), { filename: path, generate: 'server' }).js.code, loader: 'js' }
    ));
    // Icons draw nothing here.
    build.onResolve({ filter: /^@lucide\/svelte$/ }, () => ({ path: 'icons', namespace: 'start-row' }));
    build.onLoad({ filter: /.*/, namespace: 'start-row' }, () => (
      { contents: 'const icon = () => {}; export { icon as ArrowRight, icon as Cpu, icon as SlidersHorizontal };', loader: 'js' }
    ));
  },
});
// The model's name only: no facts are asked for while rendering.
mock.module('./selectedModelFacts.svelte', () => ({ selectedModelFacts: () => ({ loading: false, find: () => undefined }) }));
const media = { matches: false, addEventListener() {}, removeEventListener() {} };
Object.assign(globalThis, {
  window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media }),
  document: globalThis.document ?? { querySelector: () => null },
});
// Dynamic: the compile plugin above must be registered before the modules load.
const { WorkbenchState } = await import('./state.svelte');
const { default: StartControls } = await import('./StartControls.svelte');

const folder = '/packs/FTB Evolution';
const model = 'anthropic/claude-haiku-4-5';
const settings: Settings = {
  lead_model: '', translate_model: model, review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: { [model]: 'medium' }, approved_chat_models: [], custom_server: '', compact_short_batches: true,
  translation: { ...translationDefaults, reuse_previous: false }, auto_upload: false, report_errors: true,
  report_untranslatable: true, propose_terms: true, check_existing: false, share_mods: true, ui_locale: 'ko',
};
// What the app works out for each check, the last one again after that: its figures count the reasoning level.
const figures = [{ low: 59.36, high: 194.85 }, { low: 112.6, high: 354.58 }];

/** `held` keeps every check out until the test lets it answer. */
function workbench(held?: Promise<void>, quoted: Partial<Pick<Scan, 'unpriced_api' | 'slow_unpriced_api'>> = {}) {
  const checks: unknown[] = [];
  const client = {
    kind: 'native',
    call: async (command: string, args: { settings?: Settings }) => {
      if (command === 'scan_selected') {
        const figure = figures[Math.min(checks.push(args), figures.length) - 1]!;
        await held;
        const scan: Scan = {
          folder, source: 'en_us', target: 'ko_kr', files: 12, entries: 340, existing: 0, pending: 340, unsupported: [],
          manual_review: [], minecraft_version: '1.21.1', estimate_expected_usd: figure.low, estimate_conservative_usd: figure.high,
          ...quoted,
        };
        return scan;
      }
      if (command === 'save_settings') return args.settings;
      throw new Error(`unexpected ${command}`);
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.settings = settings;
  wb.folder = folder;
  return { wb, checks };
}

/** The start row as it renders for `wb`. */
function startRow(wb: InstanceType<typeof WorkbenchState>): string {
  return render(StartControls, { props: { wb } }).body;
}

test('the start row shows the figure with a level set, and a new level checks the pack again', async () => {
  const { wb, checks } = workbench();
  expect(await wb.scanSelected()).toBe(true);
  const row = startRow(wb);
  expect(row).toContain(`${settingsCopy.ko.effort} ${settingsCopy.ko.medium}`);
  expect(row).toContain(wb.text.estimate);
  expect(row).toContain(wb.money(figures[0]!.low));
  expect(row).toContain(wb.money(figures[0]!.high));
  expect(row).not.toContain(wb.text.noEstimate);

  // Another setting keeps the check and its figure.
  await wb.saveSettingsPatch({ auto_upload: true });
  expect(wb.checked).not.toBeNull();
  expect(wb.checkDue).toBe(false);

  // Another level: the figure it showed no longer holds, so the draft checks again, as for another model.
  await wb.saveSettingsPatch({ model_efforts: { [model]: 'high' } });
  expect(wb.checked).toBeNull();
  expect(wb.checkDue).toBe(true);
  expect(startRow(wb)).not.toContain(wb.money(figures[0]!.low));
  // The pack and its language pair stay.
  expect([wb.folder, wb.pair.source, wb.pair.target]).toEqual([folder, 'en_us', 'ko_kr']);
  expect(await wb.scanSelected()).toBe(true);
  expect(checks).toHaveLength(2);
  expect(startRow(wb)).toContain(wb.money(figures[1]!.low));

  // A term model, or its level, is in the figure too.
  await wb.saveSettingsPatch({ terms_model: 'anthropic/claude-sonnet-5-5' });
  expect(wb.checkDue).toBe(true);
  expect(await wb.scanSelected()).toBe(true);
  await wb.saveSettingsPatch({ model_efforts: { [model]: 'high', 'anthropic/claude-sonnet-5-5': 'low' } });
  expect(wb.checkDue).toBe(true);
});

test('an unpriced API used for terms is not advertised as a free local job', async () => {
  const { wb } = workbench(undefined, { unpriced_api: true });
  wb.settings = { ...settings, translate_model: 'ollama/local', terms_model: 'dashscope/qwen-plus' };
  await wb.scanSelected();
  expect(startRow(wb)).toContain(wb.text.unpricedApi);
  expect(startRow(wb)).not.toContain(wb.text.localCost);
});

test('adding an unpriced fallback invalidates the old estimate', async () => {
  const { wb } = workbench();
  await wb.scanSelected();
  expect(wb.checked).not.toBeNull();
  await wb.saveSettingsPatch({ fallbacks: { translate_model: ['dashscope/qwen-plus'] } });
  expect(wb.checked).toBeNull();
  expect(wb.checkDue).toBe(true);
});

test('a check a new level overtakes never shows its figure', async () => {
  const held = Promise.withResolvers<void>();
  const { wb, checks } = workbench(held.promise);
  const first = wb.scanSelected();
  await wb.saveSettingsPatch({ model_efforts: { [model]: 'low' } });
  held.resolve();
  expect(await first).toBe(false);
  expect(wb.checked).toBeNull();
  expect(wb.checkDue).toBe(true);
  expect(await wb.scanSelected()).toBe(true);
  expect(checks).toHaveLength(2);
  expect(startRow(wb)).toContain(wb.money(figures[1]!.low));
});
