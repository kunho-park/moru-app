import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import { signInCause, type ChatEvent, type DesktopClient, type Settings } from './ipc';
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
Object.assign(globalThis, { window: Object.assign(globalThis.window ?? {}, { matchMedia: () => media }) });
// Dynamic: the compile plugin above must be registered before the module loads.
const { WorkbenchState, chatNotice } = await import('./state.svelte');

const settings: Settings = {
  lead_model: 'anthropic/fixture', translate_model: '', review_model: '', terms_model: '', summarize_model: '', review_merge_model: '',
  model_efforts: {}, approved_chat_models: [], ai: '', preset: 'balanced', review: null, auto_apply: true, theme: null, target: '', notify: true, custom_server: '', compact_short_batches: true, translation: { ...translationDefaults }, auto_upload: true, report_errors: true,
  report_untranslatable: true, propose_terms: true, check_existing: true, share_mods: true, ui_locale: 'ko',
};

function workbench(reply: (emit: (event: ChatEvent) => void) => Promise<unknown>) {
  const calls: string[] = [];
  const client = {
    kind: 'native',
    call: (command: string, _args: unknown, onEvent?: (event: ChatEvent) => void) => {
      calls.push(command);
      return command === 'chat' ? reply(event => onEvent?.(event)) : Promise.reject(new Error(`unexpected ${command}`));
    },
  } as unknown as DesktopClient;
  const wb = new WorkbenchState(client);
  wb.connection = 'connected';
  wb.settings = settings;
  return { wb, calls };
}

test('a chat model reads a translate request; without one the direct controls answer it', async () => {
  const { wb, calls } = workbench(async emit => {
    emit({ event: 'text', text: '찾아볼게요.' });
    return { id: 'session', usage: [] };
  });
  wb.submit('ATM10 번역해줘');
  for (let turn = 0; turn < 50 && wb.thread.inFlight; turn++) await Promise.resolve();
  expect(calls).toEqual(['chat']);
  expect(wb.thread.entries.map(entry => entry.kind)).toEqual(['user', 'assistant']);
  // A slash command stays a direct control even with a chat model.
  wb.submit('/모드팩 atm');
  expect(wb.dialog).toMatchObject({ kind: 'folder', text: 'atm' });
  expect(calls).toEqual(['chat']);

  const direct = workbench(() => Promise.reject(new Error('no chat model')));
  direct.wb.settings = { ...settings, lead_model: '' };
  direct.wb.submit('ATM10 번역해줘');
  await Promise.resolve();
  expect(direct.calls).toEqual(['list_launchers']);
});

test('a model allowed in the native prompt joins the settings list', async () => {
  const { wb } = workbench(async emit => {
    emit({ event: 'allowed', models: ['anthropic/fixture'] });
    return { id: 'session', usage: [] };
  });
  await wb.sendChat('hi');
  expect(wb.settings?.approved_chat_models).toEqual(['anthropic/fixture']);
});

test('declining the prompt leaves no message behind and no error', async () => {
  const { wb } = workbench(() => Promise.reject('Cancelled by the user.'));
  await wb.sendChat('hi');
  expect(wb.thread.entries).toEqual([]);
  expect(wb.notice).toBeNull();
});

test('chat errors show a localized cause and keep the raw text as detail', async () => {
  const { wb } = workbench(() => Promise.reject('chat-timeout: Chat timed out.'));
  await wb.sendChat('hi');
  expect(wb.notice).toEqual({ title: 'chatTimeout', detail: 'Chat timed out.' });
  expect(chatNotice('chat-limit: over')).toEqual({ title: 'chatLimit', detail: 'over' });
  expect(chatNotice('Another operation is still using this job or session.').title).toBe('error');
  // The account's cause stays in the text: the notice puts it in words.
  const signedOut = workbench(() => Promise.reject('chat-connect: signin-expired: 만료됐어요.')).wb;
  await signedOut.sendChat('hi');
  expect(signedOut.notice).toEqual({ title: 'chatConnect', detail: 'signin-expired: 만료됐어요.' });
  expect(signInCause(signedOut.notice?.detail)).toBe('expired');
});
