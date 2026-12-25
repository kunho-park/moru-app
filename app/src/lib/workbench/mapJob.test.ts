import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Job, MapCopy, Scan, Settings } from './ipc';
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
  document: globalThis.document ?? { activeElement: null, querySelector: () => null },
  HTMLInputElement: class {}, HTMLTextAreaElement: class {},
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState } = await import('./state.svelte');
const { ToolCard, Turn, runTool } = await import('./chatTools.svelte');

const folder = '/saves/Old Castle';
const instance = { name: 'Old Castle', version: null, minecraft_version: '1.20.1', loader: null, icon: null, map: true };
const scan: Scan = {
  folder, source: 'en_us', target: 'ko_kr', files: 4, entries: 340, existing: 0, pending: 340, unsupported: [], manual_review: [], offers: [],
  minecraft_version: '1.20.1', map: {
    name: 'Old Castle', release: '1.20.1', regions: 12, chunks: 3000, sources: { signs: 300, functions: 40 },
    unreadable: { compressions: { 127: 2 }, damaged_chunks: 0, files: [] },
    left: [{ text: 'Castle Key', reason: 'command', count: 3, place: 'level.dat!/names#castle_key' }],
  },
};
const settings: Settings = {
  lead_model: '', translate_model: 'ollama/translator', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true, custom_server: '', compact_short_batches: true,
  translation: { ...translationDefaults, reuse_previous: true }, auto_upload: true,
  report_errors: true, report_untranslatable: true, propose_terms: true, check_existing: true, share_mods: true, ui_locale: 'ko',
};
const job: Job = {
  id: 'job-1', modpack: folder, display_name: null, instance, can_open_instance: true, export_directory: null, export_automatic: false,
  source: 'en_us', target: 'ko_kr', model: 'ollama/translator', reasoning_effort: null, max_concurrent: 4, state: 'completed', pause: null,
  usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 }, api_price_known: false,
  is_example: false, is_mock: false, is_map: true, auto_publish: false, publication: null, now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false,
  created_ms: 1, updated_ms: 2,
};
const tooLong = 'text is too long for a sign (4 lines of about 10 full-width or 15 Latin characters); shorten it';
const copy = (zip: boolean): MapCopy => ({
  directory: zip ? '/saves' : '/saves/Old Castle 한글패치', path: zip ? '/saves/Old Castle 한글패치.zip' : '/saves/Old Castle 한글패치',
  zip, translated: 338, withheld: {
    rows: [{ id: { file: 'level.dat!/signs/overworld', key: '1_64_1.front', source_digest: 'a' }, status: 'failed', reasons: [tooLong] }], files: [],
  },
  left: scan.map!.left, open_error: null,
});

function workbench(answers: Record<string, (args: Record<string, unknown>) => unknown> = {}) {
  const calls: { command: string; args: Record<string, unknown> }[] = [];
  const client = {
    kind: 'native',
    async call(command: string, args: Record<string, unknown>) {
      calls.push({ command, args });
      if (answers[command]) return answers[command](args);
      switch (command) {
        case 'choose_map': return folder;
        case 'selected_instance': return instance;
        case 'scan_selected': return scan;
        case 'start_job': throw 'stopped here';
        case 'export_map': return copy(args.zip as boolean);
        default: throw new Error(`unexpected ${command}`);
      }
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.settings = settings;
  wb.webOrigin = 'https://moru.gg';
  return { wb, calls, commands: () => calls.map(call => call.command) };
}

test('a picked map is checked like a pack, asks moru.gg for nothing and starts', async () => {
  const { wb, calls, commands } = workbench();
  wb.open('map');
  expect(await wb.chooseMap(true)).toBe(true);
  expect(calls[0]).toEqual({ command: 'choose_map', args: { zip: true } });
  expect(wb.dialog).toBeNull();
  expect(wb.checked?.map?.regions).toBe(12);
  expect(commands()).not.toContain('existing_translation');
  expect(commands()).not.toContain('previous_translation');
  expect(wb.runTranslation(null, { capUsd: null })).rejects.toBe('stopped here');
  expect(calls.at(-1)).toEqual({ command: 'start_job', args: { source: 'en_us', target: 'ko_kr', order: { capUsd: null } } });
});

test('a picker the person closed leaves the map window open', async () => {
  const { wb, commands } = workbench({ choose_map: () => null });
  wb.open('map');
  expect(await wb.chooseMap(false)).toBe(false);
  expect(wb.dialog?.kind).toBe('map');
  expect(commands()).toEqual(['choose_map']);
});

test('a folder that is not a map says what to choose instead', async () => {
  const raw = 'world-bedrock: This is a Bedrock world. Only Java Edition maps can be translated.';
  const { wb } = workbench({ choose_map: () => { throw raw; } });
  await wb.chooseMap(false);
  expect(wb.notice?.cause).toStartWith('베드락 월드예요.');
  expect(wb.notice?.detail).toBe(raw);
});

test('a finished map is saved as a folder or a ZIP', async () => {
  const { wb, commands } = workbench();
  wb.jobs = [job];
  await wb.saveMap(job.id, false);
  expect(wb.mapCopies.get(job.id)?.left.map(left => left.text)).toEqual(['Castle Key']);
  // What to fix is listed as any export's is.
  expect(wb.exportWithheld(job.id)?.rows.map(row => row.id.key)).toEqual(['1_64_1.front']);
  expect(wb.jobs[0]?.export_directory).toBe('/saves/Old Castle 한글패치');
  await wb.saveMap(job.id, true);
  expect(wb.jobs[0]?.export_directory).toBe('/saves');
  expect(commands()).toEqual(['export_map', 'export_map']);
  wb.showJob(job.id);
  expect(wb.commands).toContain('export');
});

test('a finished map can also export only a resource pack when language keys cover rows', async () => {
  const pack = {
    directory: '/resourcepacks', path: '/resourcepacks/Old Castle.zip',
    translated: 340, of: 340, withheld: { rows: [], files: [] }, open_error: null,
  };
  const { wb, commands } = workbench({ export_map_pack: () => pack });
  const mapJob = { ...job, after: { ...job.after!, pack_rows: 340 } };
  wb.jobs = [mapJob];
  expect(wb.mapPackCoverage(mapJob)).toEqual({ covered: 340, total: 340, full: true });
  await wb.saveMapPack(mapJob.id);
  expect(wb.mapPacks.get(mapJob.id)).toEqual(pack);
  expect(wb.jobs[0]?.export_directory).toBe('/resourcepacks');
  expect(commands()).toEqual(['export_map_pack']);
});

test('the chat saves a map’s copy, and never applies one', async () => {
  const { wb, calls } = workbench();
  wb.jobs = [job];
  wb.showJob(job.id);
  const run = (tool: string, args = {}) =>
    runTool(wb, new Turn(wb.thread, job.id, null, { ...wb.pair }), new ToolCard(tool, args));
  // Names only: a folder's path never reaches the model.
  expect(await run('export', { zip: true })).toEqual({
    status: 'done', result: {
      saved: 'Old Castle 한글패치.zip', zip: true, translated: 338, kept_in_source: 1, lines_left_in_source: 1,
      left_out: [{ file: 'level.dat!/signs/overworld', key: '1_64_1.front', reason: tooLong }],
    },
  });
  expect((await run('apply_to_instance')).status).toBe('failed');
  expect(calls).toEqual([{ command: 'export_map', args: { id: job.id, zip: true } }]);
});
