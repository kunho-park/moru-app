import { expect, test } from 'bun:test';
import type { Job } from './ipc';
import { toolboxCopy, toolGroup } from './toolboxCopy';
import {
  availableJobs, deviceSignIn, disabledReason, initialDraft, listedTools, manualSignInLink, prepareNextRun, secretKind, validate,
  type ToolContext, type ToolField, type ToolKind, type ToolSpec,
} from './toolboxForm';

const field = (name: string, kind: ToolKind, required = false): ToolField => ({ name, kind, required, default: null, choices: [], help: '' });
const tool = (id: string, fields: ToolField[], stdin: ToolSpec['stdin'] = 'none'): ToolSpec => ({ id, fields, stdin, about: '' });
const picked = { handle: 'opaque-picker-handle', label: 'Selected path' };
const savedJob: Job = {
  id: 'job-1', modpack: '/fixtures/sample-pack', source: 'de_de', target: 'ja_jp', model: 'ollama/sample',
  reasoning_effort: null, max_concurrent: 15,
  state: 'completed', pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
  auto_publish: false,
  display_name: null, instance: null, can_open_instance: false, export_directory: null, export_automatic: false,
  api_price_known: false, is_example: false, is_mock: false, publication: null, now: { state: 'done' }, goes_on: true, crew: { translate: 'ollama/test', terms: 'ollama/test', review: 'ollama/test', merge: 'ollama/test', depth: 'full' }, over_usd: null, quality: null, after: null, taken: null, apply: false, applied: false, created_ms: 1, updated_ms: 2,
};
const context: ToolContext = {
  native: true, webOrigin: 'https://moru.gg', folder: savedJob.modpack,
  source: 'en_us', target: 'ko_kr', translateModel: 'openai/sample', leadModel: '', reviewModel: '',
  jobs: [savedJob], selectedJob: savedJob, liveId: null,
};

test('scan requires a native file grant and sends its handle, not a displayed path', () => {
  const spec = tool('scan', [field('source', 'text'), field('target', 'text'), field('modpack_path', 'folder', true)]);
  const draft = initialDraft(spec, context);
  expect(validate(spec, draft, context).issue).toEqual({ key: 'missing', field: 'modpack_path' });
  draft.paths.modpack_path = picked;
  expect(validate(spec, draft, context)).toEqual({
    values: { source: 'de_de', target: 'ja_jp', modpack_path: picked.handle }, stdin: null,
  });
});

test('alternate job data requires its own source and job ID', () => {
  const spec = tool('review list', [field('data_dir', 'folder'), field('job', 'text', true), field('modpack_root', 'folder')]);
  const draft = initialDraft(spec, context);
  expect(validate(spec, draft, context).values).toEqual({ job: savedJob.id });
  draft.paths.data_dir = picked;
  draft.text.job = '../other-job';
  expect(validate(spec, draft, context).issue).toEqual({ key: 'invalidJob', field: 'job' });
  draft.text.job = 'other-job';
  expect(validate(spec, draft, context).issue).toEqual({ key: 'missing', field: 'modpack_root' });
});

test('review replacement preserves literal whitespace and empty replacement', () => {
  const spec = tool('review replace', [field('job', 'text', true), field('find', 'text', true), field('replacement', 'text', true)]);
  const draft = initialDraft(spec, context);
  draft.text.find = ' ';
  expect(validate(spec, draft, context).values).toEqual({ job: savedJob.id, find: ' ', replacement: '' });
});

test('scripted jobs stay out of publishing and live retranslation; resuming needs the original script', () => {
  const scriptedJob: Job = { ...savedJob, id: 'script-1', state: 'paused', is_mock: true };
  const current: ToolContext = { ...context, jobs: [scriptedJob, { ...scriptedJob, id: 'script-2', state: 'completed' }, savedJob] };
  expect(availableJobs('publish', current).map(job => job.id)).toEqual([savedJob.id]);
  expect(availableJobs('review retranslate', current).map(job => job.id)).toEqual([savedJob.id]);
  const spec = tool('translate', [field('resume', 'text'), field('target', 'text'), field('model', 'text'), field('mock', 'file')]);
  const draft = initialDraft(spec, current);
  draft.text.resume = scriptedJob.id;
  expect(validate(spec, draft, current).issue).toEqual({ key: 'missing', field: 'mock' });
  draft.paths.mock = picked;
  expect(validate(spec, draft, current).values).toEqual({ resume: scriptedJob.id, mock: picked.handle });
});

test('repeated scopes and large integer IDs remain typed and exact', () => {
  const glossary = tool('glossary add', [field('scope', 'multi_text'), field('json', 'flag')]);
  const scopeDraft = initialDraft(glossary, context);
  scopeDraft.multi.scope = [{ id: 1, value: 'item.*' }, { id: 2, value: 'block.*' }];
  scopeDraft.flags.json = true;
  expect(validate(glossary, scopeDraft, context).values).toEqual({ scope: ['item.*', 'block.*'], json: true });
  const undo = tool('review undo', [field('batch', 'number', true)]);
  const numberDraft = initialDraft(undo, context);
  numberDraft.text.batch = '18446744073709551615';
  expect(validate(undo, numberDraft, context).values?.batch).toBe('18446744073709551615');
  numberDraft.text.batch = '18446744073709551616';
  expect(validate(undo, numberDraft, context).issue?.key).toBe('invalidNumber');
});

test('a ChatGPT plan does not forward API keys, alternate endpoints or unsupported settings', () => {
  const spec = tool('llm chat', ['provider', 'model', 'prompt', 'base_url', 'reasoning'].map(name => field(name, 'text')), 'secret');
  for (const provider of ['chatgpt', 'openai-codex']) {
    const draft = initialDraft(spec, context);
    draft.text = { provider, model: 'some-model', prompt: 'Hello', base_url: 'http://127.0.0.1:1234/v1', reasoning: 'high' };
    draft.stdin = 'unsubmitted input';
    expect(disabledReason(spec.id, 'base_url', draft, context)).toBe('noPlanEndpoint');
    expect(disabledReason(spec.id, 'reasoning', draft, context)).toBe('planParameter');
    expect(validate(spec, draft, context)).toEqual({
      values: { provider, model: 'some-model', prompt: 'Hello' }, stdin: null,
    });
  }
});

test('only the desktop API key mode has required private input', () => {
  const spec = tool('auth login', [field('provider', 'text', true), field('device', 'flag'), field('api_key', 'flag')], 'secret');
  const draft = initialDraft(spec, context);
  draft.text.provider = 'anthropic';
  expect(secretKind(spec, draft, context)).toBe('apiKeyInput');
  expect(validate(spec, draft, context).issue).toEqual({ key: 'missing', field: 'stdin' });
  draft.text.provider = 'chatgpt';
  draft.flags = { device: true, api_key: true };
  expect(validate(spec, draft, context)).toEqual({ values: { provider: 'chatgpt' }, stdin: null });
  // Only Codex's sign-in has a code to ask for.
  draft.text.provider = 'openai-codex';
  expect(validate(spec, draft, context)).toEqual({ values: { provider: 'openai-codex', device: true }, stdin: null });
});

test('diagnostic JSON is checked against the actual input format', () => {
  const spec = tool('placeholder restore', [], 'json');
  const draft = initialDraft(spec, context);
  draft.stdin = '{"text":"Hello","translated":42}';
  expect(validate(spec, draft, context).issue).toEqual({ key: 'invalidJson', field: 'stdin' });
  draft.stdin = '{"text":"Hello","translated":"안녕"}';
  expect(validate(spec, draft, context).stdin).toBe(draft.stdin);
  expect(toolGroup(spec.id)).toBe('diagnostics');
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) expect(toolboxCopy(locale).name(spec.id)).not.toBe(spec.id);
});

test('scan options use localized labels in every display language', () => {
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    for (const name of ['source', 'target', 'hardcoded', 'modpack_path', 'cache_dir', 'timings', 'json']) {
      expect(toolboxCopy(locale).field('scan', name)).not.toBe(name);
    }
  }
});

test('a completed run preserves JSON for a repeat but always removes private input', () => {
  for (const stdin of ['json', 'secret'] as const) {
    const spec = tool(stdin === 'json' ? 'placeholder protect' : 'auth login', [], stdin);
    const draft = initialDraft(spec, context);
    draft.stdin = stdin === 'json' ? '  ["keep the formatting"]\n' : 'private input';
    prepareNextRun(spec, draft);
    if (stdin === 'json') expect(validate(spec, draft, context).stdin).toBe('  ["keep the formatting"]\n');
    else expect(draft.stdin).toBe('');
  }
});

test('developer diagnostics are listed only in dev and preview builds', () => {
  const specs = ['scan', 'agent run', 'placeholder protect', 'glossary list'].map(id => tool(id, []));
  expect(listedTools(specs, false).map(spec => spec.id)).toEqual(['scan', 'glossary list']);
  expect(listedTools(specs, true)).toHaveLength(4);
});

test('native publishing and glossary sync require the exact official site, independent of build channel', () => {
  const sync = tool('glossary sync', [field('web', 'text')]);
  const publish = tool('publish', [field('web', 'text'), field('token_stdin', 'flag')], 'secret');
  const draft = initialDraft(publish, context);
  draft.flags.token_stdin = true;
  draft.stdin = crypto.randomUUID();
  for (const web of ['', 'https://moru.gg', 'https://moru.gg/']) {
    draft.text.web = web;
    expect(validate(sync, draft, context).issue).toBeUndefined();
    expect(validate(publish, draft, context).stdin).toBe(draft.stdin);
  }
  for (const web of ['http://127.0.0.1:8080', 'https://moru.gg.invalid', 'https://moru.gg:8080', 'https://moru.gg/path/..', 'https://moru.gg//']) {
    draft.text.web = web;
    expect(secretKind(publish, draft, context)).toBeNull();
    expect(validate(sync, draft, context).issue?.key).toBe('sameWeb');
    expect(validate(publish, draft, context).issue?.key).toBe('sameWeb');
  }
});

test('portable publishing and sync require the configured loopback port and never accept tokens', () => {
  const portable = { ...context, native: false, webOrigin: 'http://127.0.0.1:4194/' };
  const sync = tool('glossary sync', [field('web', 'text')]);
  const publish = tool('publish', [field('web', 'text'), field('token_stdin', 'flag')], 'secret');
  const draft = initialDraft(publish, portable);
  for (const spec of [publish, sync]) {
    draft.text.web = '';
    expect(validate(spec, draft, portable).issue).toBeUndefined();
    draft.text.web = 'http://127.0.0.1:4194';
    expect(validate(spec, draft, portable).issue).toBeUndefined();
    draft.text.web = 'http://127.0.0.1:4195';
    expect(validate(spec, draft, portable).issue?.key).toBe('sameWeb');
    draft.text.web = '';
    for (const webOrigin of [null, 'https://moru.gg', 'http://localhost:4194', 'http://127.0.0.1:0']) {
      expect(validate(spec, draft, { ...portable, webOrigin }).issue?.key)
        .toBe(spec.id === 'publish' ? 'publishUnavailable' : 'syncUnavailable');
    }
  }
  draft.flags.token_stdin = true;
  draft.stdin = crypto.randomUUID();
  expect(secretKind(publish, draft, portable)).toBeNull();
  expect(validate(publish, draft, portable).issue?.key).toBe('tokenUnavailable');
});

test('manual sign-in offers only a complete official link for explicit copying', () => {
  const url = 'https://auth.openai.com/api/accounts/authorize?response_type=code';
  expect(manualSignInLink(url)).toBeNull();
  expect(manualSignInLink(`${url}\n`)).toBe(url);
  const codex = 'https://auth.openai.com/oauth/authorize?response_type=code';
  expect(manualSignInLink(`${codex}\n`)).toBe(codex);
  const page = 'https://auth.openai.com/codex/device';
  expect(deviceSignIn(`${page}\nABCD-1234`)).toBeNull();
  expect(deviceSignIn(`${page}\nABCD-1234\n`)).toEqual({ url: page, code: 'ABCD-1234' });
  // Port 1455 was taken after the link went out.
  expect(deviceSignIn(`${codex}\n${page}\nABCD-1234\n`)?.code).toBe('ABCD-1234');
  expect(deviceSignIn(`${page.replace('openai.com', 'openai.com.invalid')}\nABCD-1234\n`)).toBeNull();
  for (const value of [`${url}&%63ode=x`, `${url}#fragment`, url.replace('openai.com', 'openai.com.invalid'), 'diagnostic']) {
    expect(manualSignInLink(`${value}\n`)).toBeNull();
  }
});
