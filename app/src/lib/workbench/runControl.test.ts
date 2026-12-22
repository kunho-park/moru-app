import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Scan, Scope, ScopePreview, Settings } from './ipc';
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
  model_efforts: {}, approved_chat_models: [], custom_server: '', compact_short_batches: true, translation: { ...translationDefaults },
  auto_upload: false, check_existing: false, report_errors: false, report_untranslatable: false, propose_terms: false, share_mods: false, ui_locale: 'ko',
};
const scan: Scan = {
  folder, source: 'en_us', target: 'ko_kr', files: 3, entries: 120, existing: 20, pending: 100, unsupported: [], manual_review: [],
  minecraft_version: '1.21.1', units: [], scope: { mods: ['jade'] }, left_out: { files: 1, lines: 5 },
};
async function workbench(scopePreview?: (scope: Scope) => Promise<ScopePreview>) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  const client = {
    kind: 'native',
    call(command: string, args: Record<string, unknown>) {
      calls.push({ command, args });
      switch (command) {
        case 'workspace_state': return Promise.resolve({
          version: '1', jobs: [], selected_folder: folder, selected_instance: null, preview: false, web_origin: null, settings, account: null,
        });
        case 'scan_selected': return Promise.resolve(scan);
        case 'scope_preview': return scopePreview!(args.scope as Scope);
        case 'start_job': return Promise.reject('Cancelled by the user.');
        case 'previous_translation': case 'list_launchers': return Promise.resolve(null);
        default: return Promise.reject(new Error(`unexpected ${command}`));
      }
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  await wb.initialize();
  return { wb, calls };
}

const numbers = (scope: Scope, pending: number): ScopePreview => ({
  scope, files: 2, entries: pending + 20, existing: 20, pending, left_out: { files: 2, lines: 100 - pending }, previous: null, estimate_expected_usd: pending / 100,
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
  expect(wb.checked).toMatchObject({ scope: { kinds: ['books'] }, pending: 60, estimate_expected_usd: 0.6, minecraft_version: '1.21.1' });
  // The same check: the start row keeps what the person set in it.
  expect(wb.checkId).toBe(check);

  await wb.runTranslation(null, false);
  expect(calls.find(call => call.command === 'start_job')?.args).toMatchObject({ source: 'en_us', target: 'ko_kr', scope: { kinds: ['books'] } });
});

test('a choice the app cannot count goes back to the one before', async () => {
  const { wb } = await workbench(() => Promise.reject('The pack moved.'));
  await wb.scanSelected();
  await wb.leaveOut({ mods: ['create'] });
  expect(wb.checked).toEqual(scan);
  expect(wb.notice?.detail).toBe('The pack moved.');
});
