import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Settings } from './ipc';

plugin({
  name: 'svelte-state-seen',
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
const { WorkbenchState } = await import('./state.svelte');

/** The app with `stored` in the window's own storage and `settings` in its file. */
async function opened(stored: Record<string, string>, settings: Partial<Settings>) {
  const storage = new Map(Object.entries(stored));
  const before = globalThis.localStorage;
  globalThis.localStorage = {
    getItem: (key: string) => storage.get(key) ?? null, setItem: (key: string, value: string) => { storage.set(key, value); },
  } as Storage;
  const file = { ui_locale: 'ko', theme: null, target: '', model_efforts: {}, translation: {}, ...settings } as Settings;
  const patches: object[] = [];
  const client = {
    kind: 'native',
    call: async (command: string, args: { patch: object }) => {
      if (command === 'patch_settings') {
        patches.push(args.patch);
        return Object.assign(file, args.patch);
      }
      if (command === 'workspace_state') {
        return {
          version: '1', jobs: [], selected_folder: null, selected_instance: null, preview: false, web_origin: '', settings: { ...file }, account: null,
        };
      }
      return new Promise(() => {});
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  await wb.initialize();
  await Bun.sleep(1);
  return { wb, patches, close: () => { globalThis.localStorage = before; } };
}

test('what only the window remembers goes to the settings file, once', async () => {
  const stored = { 'moru:theme': 'light', 'moru.introSeen': '1', 'moru:first-setup-dismissed': '1' };
  const first = await opened(stored, {});
  expect(first.patches).toEqual([{ seen: ['intro', 'first_setup'], theme: 'light' }]);
  first.wb.saw('older_jobs');
  await Bun.sleep(1);
  expect(first.patches[1]).toEqual({ seen: ['intro', 'first_setup', 'older_jobs'] });
  first.close();

  const again = await opened(stored, { theme: 'dark', seen: ['intro', 'first_setup'] });
  expect(again.patches).toEqual([]);
  again.close();
});

test('a window that lost its storage goes by the file', async () => {
  const { wb, patches, close } = await opened({}, { seen: ['first_setup'] });
  expect([wb.setup, wb.hasSeen('first_setup'), wb.hasSeen('intro'), patches]).toEqual([false, true, false, []]);
  close();
});
