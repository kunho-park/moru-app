import { expect, test } from 'bun:test';
import type { Job } from './ipc';
import { toolboxCopy, toolGroup } from './toolboxCopy';
import {
  availableJobs, confirmation, disabledReason, initialDraft, secretKind, validate,
  type ToolContext, type ToolField, type ToolKind, type ToolSpec,
} from './toolboxForm';

const field = (name: string, kind: ToolKind, required = false): ToolField => ({ name, kind, required, default: null, choices: [], help: '' });
const tool = (id: string, fields: ToolField[], stdin: ToolSpec['stdin'] = 'none'): ToolSpec => ({ id, fields, stdin, about: '' });
const picked = { handle: 'opaque-picker-handle', label: 'Selected path' };
const savedJob: Job = {
  id: 'job-1', modpack: '/fixtures/sample-pack', source: 'de_de', target: 'ja_jp', model: 'ollama/sample',
  state: 'completed', pause: null, usage: { calls: 0, input: 0, output: 0, cache_read: 0, cache_write: 0, cost: 0 },
  api_price_known: false, is_example: false, is_mock: false, publication: null, created_ms: 1, updated_ms: 2,
};
const context: ToolContext = {
  native: true, preview: false, webOrigin: 'https://moru.gg', folder: savedJob.modpack,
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
  expect(confirmation(spec.id, draft, current)).toBe('write');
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

test('the public ChatGPT plan does not forward API keys, alternate endpoints or unsupported settings', () => {
  const spec = tool('llm chat', ['provider', 'model', 'prompt', 'base_url', 'reasoning'].map(name => field(name, 'text')), 'secret');
  const draft = initialDraft(spec, context);
  draft.text = { provider: 'chatgpt', model: 'some-model', prompt: 'Hello', base_url: 'http://127.0.0.1:1234/v1', reasoning: 'high' };
  draft.stdin = 'unsubmitted input';
  expect(disabledReason(spec.id, 'base_url', draft, context)).toBe('noPlanEndpoint');
  expect(disabledReason(spec.id, 'reasoning', draft, context)).toBe('planParameter');
  expect(confirmation(spec.id, draft, context)).toBe('send');
  expect(validate(spec, draft, context)).toEqual({
    values: { provider: 'chatgpt', model: 'some-model', prompt: 'Hello' }, stdin: null,
  });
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
