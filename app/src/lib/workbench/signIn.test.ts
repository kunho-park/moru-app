import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import { copy } from './copy';
import { errorDetail, signInCause, type CodexAccount, type CodexStep, type DesktopClient, type Model } from './ipc';

// Compile runes modules (`*.svelte.ts`) so the real connection state runs here.
plugin({
  name: 'svelte-runes',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});

/** Timers the window set, run by hand: a sign-in waits minutes. */
const timers = new Map<number, { run: () => void; ms: number }>();
let timer = 0;
Object.assign(globalThis, {
  window: Object.assign(globalThis.window ?? {}, {
    setTimeout: (run: () => void, ms: number) => { timers.set(++timer, { run, ms }); return timer; },
    clearTimeout: (id: number) => { timers.delete(id); },
  }),
});
// Dynamic: the compile plugin above must be registered before the modules load.
const { ChatGptConnection } = await import('./chatgpt.svelte');
const { CodexConnection } = await import('./codex.svelte');
const { PlanConnections } = await import('./plans.svelte');
const { accountCause, signInNotice, signInText } = await import('./signIn.svelte');

type Answer = (args: Record<string, unknown>, emit: (event: unknown) => void) => unknown;
/** The app's side: `answers` by command, each called with its arguments and event listener. */
function app(answers: Record<string, Answer>) {
  const calls: string[] = [];
  const client = {
    kind: 'native',
    call: async (command: string, args: Record<string, unknown>, emit: (event: unknown) => void) => {
      calls.push(command);
      if (!answers[command]) throw new Error(`unexpected ${command}`);
      return answers[command](args, emit);
    },
  } as unknown as DesktopClient;
  return { client, calls };
}
const settle = async () => { for (let turn = 0; turn < 40; turn++) await Promise.resolve(); };
const refuse = (error: string) => () => Promise.reject(error);
const owner = Symbol();

const luna: Model = { id: 'chatgpt/gpt-6-luna', name: 'Luna', recommended: ['translate_model', 'lead_model'] };
const signedOut: Record<string, Answer> = {
  chatgpt_account: () => 'signed_out', chatgpt_profiles: () => [], chatgpt_cancel: () => 'signed_out',
};

test('an error crosses with its cause and reads without it', () => {
  const error = 'signin-not-eligible: 쓸 수 없는 계정이에요.';
  // Alone, from a chat that stopped, and from a row a retry could not translate.
  for (const before of ['', 'chat-stopped: ', 'Model request unavailable: ']) {
    expect(signInCause(before + error)).toBe('not-eligible');
    expect(errorDetail(before + error)).toBe(`${before}쓸 수 없는 계정이에요.`);
  }
  // A paused job keeps the code alone.
  expect(accountCause(copy('en'), 'signin-expired')).toBe(copy('en').signInExpired);
  expect(accountCause(copy('ko'), '')).toBeNull();
  // An unnamed failure is no matter of signing in, and a server's words are no cause.
  for (const other of ['signin-failed: 모델 목록', 'GET /signin-callback: 404', 'Cancelled by the user.', new Error('chat-limit: over')]) {
    expect(signInCause(other)).toBeNull();
  }
  expect(errorDetail('signin-failed: 모델 목록')).toBe('모델 목록');
});

test('every cause has words in every language', () => {
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    for (const key of Object.values(signInText)) expect(copy(locale)[key].length).toBeGreaterThan(0);
  }
  const text = copy('ko');
  expect(signInNotice(text, 'chatGptAccountError', { cause: 'in-use', detail: '' })).toEqual({
    title: 'chatGptAccountError', cause: text.signInInUse, detail: undefined,
  });
  expect(signInNotice(text, 'chatGptActionError', { cause: 'failed', detail: 'raw' })).toEqual({
    title: 'chatGptActionError', cause: undefined, detail: 'raw',
  });
});

test('a sign-in that ends without an account keeps its cause and offers Codex where it helps', async () => {
  for (const [error, cause, offered] of [
    ['signin-denied: 허용 안 함', 'denied', true],
    ['signin-timed-out: 시간 초과', 'timed-out', true],
    ['signin-browser: 브라우저', 'browser', true],
    ['signin-clock: 시계', 'clock', true],
    ['signin-network: 연결 안 됨', 'network', false],
    ['signin-keychain: 잠김', 'keychain', false],
    ['the bridge broke', 'failed', false],
  ] as const) {
    const { client } = app({ ...signedOut, chatgpt_login: refuse(error) });
    const chatgpt = new ChatGptConnection(client);
    await chatgpt.refresh();
    expect(chatgpt.offerCodex).toBe(false);
    await chatgpt.login(owner);
    await settle();
    expect(chatgpt.actionError).toEqual({ action: 'login', cause, detail: errorDetail(error) });
    expect([chatgpt.account, chatgpt.ended, chatgpt.offerCodex]).toEqual(['signed_out', cause, offered]);
  }
});

test('Codex is offered while the browser is open and after the person gives up on it', async () => {
  const { client } = app({ ...signedOut, chatgpt_login: () => new Promise(() => {}) });
  const chatgpt = new ChatGptConnection(client);
  await chatgpt.refresh();
  void chatgpt.login(owner);
  await settle();
  expect([chatgpt.ownsLogin(owner), chatgpt.offerCodex]).toEqual([true, true]);
  // Another surface's owner cannot end it.
  chatgpt.cancelLogin(Symbol());
  expect(chatgpt.action).toBe('login');
  chatgpt.cancelLogin(owner);
  await settle();
  expect([chatgpt.action, chatgpt.ended, chatgpt.actionError, chatgpt.offerCodex]).toEqual([null, 'cancelled', null, true]);

  // The app stopped answering: the window's own wait ends it the same way.
  void chatgpt.login(owner);
  await settle();
  for (const { run, ms } of [...timers.values()]) if (ms === 6 * 60_000) run();
  await settle();
  expect([chatgpt.actionError?.cause, chatgpt.offerCodex]).toEqual(['timed-out', true]);
});

test('an account in use elsewhere or a plan that is not let in says so and offers Codex', async () => {
  const busy = new ChatGptConnection(app({ chatgpt_account: refuse('signin-in-use: 다른 창') }).client);
  await busy.refresh();
  expect([busy.account, busy.accountError?.cause, busy.offerCodex]).toEqual([null, 'in-use', true]);
  expect([busy.problem?.title, busy.problem?.cause]).toEqual(['chatGptAccountError', 'in-use']);

  const refused = new ChatGptConnection(app({
    ...signedOut, chatgpt_account: () => 'connected', model_catalog: refuse('signin-not-eligible: 쓸 수 없는 계정'),
  }).client);
  await refused.refresh();
  await settle();
  expect(refused.catalog).toEqual({ state: 'error', problem: { cause: 'not-eligible', detail: '쓸 수 없는 계정' } });
  expect([refused.account, refused.models, refused.offerCodex]).toEqual(['connected', null, true]);
  // Signed in and still no way on: the account's own card says so too.
  expect([refused.problem?.title, refused.problem?.cause]).toEqual(['chatGptModelsError', 'not-eligible']);
});

test('signing out keeps its cause when ChatGPT did not confirm it', async () => {
  let account = 'connected';
  const chatgpt = new ChatGptConnection(app({
    ...signedOut, chatgpt_account: () => account, model_catalog: () => [luna],
    chatgpt_logout: () => { account = 'signed_out'; return Promise.reject('signin-unrevoked: 확인 못 함'); },
  }).client);
  await chatgpt.refresh();
  await settle();
  expect(chatgpt.models).toEqual([luna]);
  await chatgpt.logout();
  await settle();
  expect([chatgpt.account, chatgpt.actionError?.action, chatgpt.actionError?.cause]).toEqual(['signed_out', 'logout', 'unrevoked']);
});

test('Codex shows its code while it waits, then whose account it is', async () => {
  const connected: CodexAccount = { state: 'connected', email: 'player@example.com', plan: 'plus' };
  let account: CodexAccount = { state: 'signed_out', email: null, plan: null };
  let step: (event: CodexStep) => void = () => {};
  let finish: (answer: CodexAccount) => void = () => {};
  const codex = new CodexConnection(app({
    codex_account: () => account, codex_cancel: () => account,
    codex_login: (_, emit) => { step = emit; return new Promise((resolve) => { finish = resolve; }); },
    model_catalog: ({ provider }) => [{ id: `${provider}/gpt-6-luna`, name: 'Luna' }],
  }).client);
  await codex.refresh();
  void codex.login(owner);
  await settle();
  step({ step: 'browser' });
  expect([codex.step?.step, codex.code]).toEqual(['browser', null]);
  step({ step: 'device', url: 'https://auth.openai.com/codex/device', code: 'ABCD-1234' });
  expect(codex.code?.code).toBe('ABCD-1234');
  account = connected;
  finish(connected);
  await settle();
  expect([codex.account, codex.label, codex.step]).toEqual(['connected', 'player@example.com · Plus', null]);
  expect(codex.models?.map(({ id }) => id)).toEqual(['openai-codex/gpt-6-luna']);

  // Switching accounts and giving up leaves the one that was there; a late step shows nothing.
  void codex.login(owner);
  await settle();
  const late = step;
  codex.cancelLogin(owner);
  late({ step: 'device', url: 'https://auth.openai.com/codex/device', code: 'LATE-0000' });
  await settle();
  expect([codex.account, codex.label, codex.code, codex.ended]).toEqual(['connected', 'player@example.com · Plus', null, 'cancelled']);
});

test('a Codex login ChatGPT no longer renews asks to sign in again', async () => {
  let state: CodexAccount['state'] = 'connected';
  const { client, calls } = app({
    codex_account: () => ({ state, email: 'player@example.com', plan: 'plus' }),
    model_catalog: () => { state = 'expired'; return Promise.reject('signin-expired: 만료'); },
    codex_logout: () => ({ state: 'signed_out', email: null, plan: null }),
  });
  const codex = new CodexConnection(client);
  await codex.refresh();
  await settle();
  expect([codex.account, codex.label, codex.models]).toEqual(['expired', 'player@example.com · Plus', null]);
  expect(calls.filter((call) => call === 'model_catalog')).toHaveLength(1);
  await codex.logout();
  expect([codex.account, codex.label]).toEqual(['signed_out', null]);
});

test('each plan’s models answer only for its own ids', async () => {
  const plans = new PlanConnections(app({
    ...signedOut, chatgpt_account: () => 'connected', codex_account: () => ({ state: 'signed_out', email: null, plan: null }),
    model_catalog: () => [luna],
  }).client);
  const stop = plans.mount();
  await settle();
  expect(plans.models).toEqual([luna]);
  expect(plans.find('chatgpt/gpt-6-luna')).toEqual(luna);
  expect(['chatgpt/gpt-6-luna', 'openai-codex/gpt-6-luna', 'openai/gpt-6-luna'].map((id) => plans.canAssign(id))).toEqual([true, false, true]);
  expect([plans.of('openai-codex')?.provider, plans.of('openai/gpt-6-luna')]).toEqual(['openai-codex', null]);
  stop();
});
