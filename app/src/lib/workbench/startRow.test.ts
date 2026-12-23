import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Scan, Settings } from './ipc';
import { translationDefaults } from './translationDefaults';

// Behavior checks for check invalidation when models, efforts, or fallbacks change.
plugin({
  name: 'svelte-state-check',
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

const { WorkbenchState, estimate, unpricedApi } = await import('./state.svelte');

const folder = '/packs/FTB Evolution';
const model = 'anthropic/claude-haiku-4-5';
const settings: Settings = {
  lead_model: '', translate_model: model, review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: { [model]: 'medium' }, approved_chat_models: [], custom_server: '', compact_short_batches: true,
  translation: { ...translationDefaults, reuse_previous: false }, auto_upload: false, report_errors: true,
  report_untranslatable: true, propose_terms: true, check_existing: false, share_mods: true, ui_locale: 'ko',
};
const figures = [{ low: 59.36, high: 194.85 }, { low: 112.6, high: 354.58 }];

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

test('a new reasoning level invalidates the old estimate and checks again', async () => {
  const { wb, checks } = workbench();
  expect(await wb.scanSelected()).toBe(true);
  expect(estimate(wb.checked)).toEqual(figures[0]!);

  await wb.saveSettingsPatch({ auto_upload: true });
  expect(wb.checked).not.toBeNull();
  expect(wb.checkDue).toBe(false);

  await wb.saveSettingsPatch({ model_efforts: { [model]: 'high' } });
  expect(wb.checked).toBeNull();
  expect(wb.checkDue).toBe(true);
  expect([wb.folder, wb.pair.source, wb.pair.target]).toEqual([folder, 'en_us', 'ko_kr']);
  expect(await wb.scanSelected()).toBe(true);
  expect(checks).toHaveLength(2);
  expect(estimate(wb.checked)).toEqual(figures[1]!);

  await wb.saveSettingsPatch({ terms_model: 'anthropic/claude-sonnet-5-5' });
  expect(wb.checkDue).toBe(true);
  expect(await wb.scanSelected()).toBe(true);
  await wb.saveSettingsPatch({ model_efforts: { [model]: 'high', 'anthropic/claude-sonnet-5-5': 'low' } });
  expect(wb.checkDue).toBe(true);
});

test('an unpriced API flag stays marked even with a local translate model', async () => {
  const { wb } = workbench(undefined, { unpriced_api: true });
  wb.settings = { ...settings, translate_model: 'ollama/local', terms_model: 'dashscope/qwen-plus' };
  await wb.scanSelected();
  expect(unpricedApi(wb.checked)).toBe(true);
});

test('adding an unpriced fallback invalidates the old estimate', async () => {
  const { wb } = workbench();
  await wb.scanSelected();
  expect(wb.checked).not.toBeNull();
  await wb.saveSettingsPatch({ fallbacks: { translate_model: ['dashscope/qwen-plus'] } });
  expect(wb.checked).toBeNull();
  expect(wb.checkDue).toBe(true);
});

test('a check overtaken by a new level is discarded', async () => {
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
  expect(estimate(wb.checked)).toEqual(figures[1]!);
});
