import type { Job } from './ipc';
import { chatgptProvider, isLocalProvider, publicProviders } from './providers';

export type ToolKind = 'text' | 'multi_text' | 'number' | 'flag' | 'choice' |
  'file' | 'folder' | 'file_or_folder' | 'save_file' | 'output_folder';
export type ToolField = {
  name: string; kind: ToolKind; required: boolean; default: string | null; choices: string[]; help: string;
};
export type ToolSpec = { id: string; about: string; fields: ToolField[]; stdin: 'none' | 'json' | 'secret' };
export type ToolPickerResult = { handle: string; label: string };
export type ToolStream = 'stdout' | 'stderr';
export type ToolEvent = { stream: ToolStream; text: string };
export type ToolResult = { exit_code: number; truncated: boolean };
export type ToolValues = Record<string, string | boolean | string[]>;

export type MultiRow = { id: number; value: string };
export type ToolDraft = {
  text: Record<string, string>;
  flags: Record<string, boolean>;
  paths: Record<string, ToolPickerResult>;
  multi: Record<string, MultiRow[]>;
  stdin: string;
  confirmed: boolean;
};
export type ToolContext = {
  native: boolean; webOrigin: string | null; folder: string | null;
  source: string; target: string; translateModel: string; leadModel: string; reviewModel: string;
  jobs: readonly Job[]; selectedJob: Job | null; liveId: string | null;
};

export const streams = ['stdout', 'stderr'] as const;
export const patternLimit = 32;
const encoder = new TextEncoder();
const isPublicProvider = (provider: string) => publicProviders.some(([id]) => id === provider);
const modelProvider = (model: string) => model.split('/', 1)[0] ?? '';
const providerPattern = /^[a-z][a-z0-9_.-]{0,63}$/;
const modelPattern = /^(?!.*:\/\/)[a-zA-Z0-9./_:+@-]{1,200}$/;
const planSlugPattern = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,199}$/;
const resumeSettings = ['source', 'target', 'model', 'minecraft_version', 'speech_level', 'term_style', 'max_concurrent'];
const maxUnsigned = 18_446_744_073_709_551_615n;
const asLocale = (value: string) => value.trim().toLowerCase().replaceAll('-', '_');

export function initialDraft(spec: ToolSpec | null, context: ToolContext): ToolDraft {
  const draft: ToolDraft = { text: {}, flags: {}, paths: {}, multi: {}, stdin: '', confirmed: false };
  if (!spec) return draft;
  const { selectedJob, source, target, translateModel, leadModel } = context;
  for (const field of spec.fields) {
    if (field.name === 'source') draft.text.source = selectedJob?.source ?? source;
    if (field.name === 'target') draft.text.target = selectedJob?.target ?? target;
    if (field.name === 'model' && spec.id === 'translate') draft.text.model = translateModel || selectedJob?.model || '';
  }
  if (spec.id === 'llm chat') {
    const model = selectedJob?.model || leadModel || translateModel;
    const provider = modelProvider(model);
    if (model.includes('/')) {
      draft.text.provider = provider;
      draft.text.model = model.slice(provider.length + 1);
    }
  }
  if (selectedJob && hasJobPicker(spec.id) && spec.id !== 'translate' && availableJobs(spec.id, context).some(job => job.id === selectedJob.id)) {
    draft.text.job = selectedJob.id;
  }
  return draft;
}

function hasJobPicker(id: string): boolean {
  return id === 'translate' || id === 'publish' || id.startsWith('review ');
}

export function isPath(kind: ToolKind): boolean {
  return kind === 'file' || kind === 'folder' || kind === 'file_or_folder' || kind === 'save_file' || kind === 'output_folder';
}

export function availableJobs(id: string, context: ToolContext): Job[] {
  return context.jobs.filter((job) => {
    if (id === 'publish') return job.state === 'completed' && !job.is_example && !job.is_mock;
    if (id === 'translate') return job.id !== context.liveId && (job.state === 'paused' || job.state === 'running');
    if (id === 'review retranslate' && job.is_mock) return false;
    if (id.startsWith('review ')) return job.id !== context.liveId;
    return true;
  });
}

export function chosenJob(id: string, draft: ToolDraft, context: ToolContext): Job | null {
  if (!hasJobPicker(id) || draft.paths.data_dir) return null;
  const selected = draft.text[id === 'translate' ? 'resume' : 'job'];
  return context.jobs.find(job => job.id === selected) ?? null;
}

export function isResuming(id: string, draft: ToolDraft): boolean {
  return id === 'translate' && Boolean(draft.text.resume?.trim());
}

export function needsJobSource(id: string, draft: ToolDraft, context: ToolContext): boolean {
  if (id !== 'publish' && !id.startsWith('review ') && !isResuming(id, draft)) return false;
  if (draft.paths.data_dir) return true;
  const job = chosenJob(id, draft, context);
  return job !== null && job.modpack !== context.folder;
}

export function required(spec: ToolSpec, field: ToolField, draft: ToolDraft, context: ToolContext): boolean {
  const { id } = spec;
  if (['modpack_root', 'modpack'].includes(field.name) && needsJobSource(id, draft, context)) return true;
  if (id === 'llm chat' && field.name === 'base_url' && draft.text.provider === 'custom') return true;
  if (id === 'publish' && field.name === 'token_stdin' && chosenJob(id, draft, context)?.publication) return true;
  if (id !== 'translate') return field.required;
  if (isResuming(id, draft)) return field.required || (field.name === 'mock' && Boolean(chosenJob(id, draft, context)?.is_mock));
  return field.required || field.name === 'target' || (field.name === 'modpack' && !context.folder) ||
    (field.name === 'model' && !context.translateModel && !draft.paths.mock);
}

type DisabledReason = 'resumeLocked' | 'liveCannotMock' | 'deviceUnavailable' | 'browserOnly' | 'planApiSeparate' |
  'localNoKey' | 'noPlanEndpoint' | 'planParameter' | 'tokenUnavailable' | 'portableOffline';
export function disabledReason(id: string, field: string, draft: ToolDraft, context: ToolContext): DisabledReason | null {
  const provider = draft.text.provider?.trim() ?? '';
  if (isResuming(id, draft)) {
    if (resumeSettings.includes(field)) return 'resumeLocked';
    if (field === 'mock' && chosenJob(id, draft, context)?.is_mock === false) return 'liveCannotMock';
  }
  if (id === 'auth login') {
    if (field === 'device') return 'deviceUnavailable';
    if (field === 'no_browser' && provider !== chatgptProvider) return 'browserOnly';
    if (field === 'api_key') {
      if (provider === chatgptProvider) return 'planApiSeparate';
      if (isLocalProvider(provider)) return 'localNoKey';
    }
  }
  if (id === 'llm chat' && provider === chatgptProvider) {
    if (field === 'base_url') return 'noPlanEndpoint';
    if (field === 'reasoning' || field === 'max_tokens') return 'planParameter';
  }
  if (field === 'offline' && ((!context.native && (id === 'glossary select' || id === 'glossary vanilla')) ||
      (id === 'translate' && (!context.native || draft.paths.mock)))) return 'portableOffline';
  if (id === 'publish' && field === 'token_stdin' && !canUseToken(context, draft.text.web)) return 'tokenUnavailable';
  return null;
}

function canUseToken(context: ToolContext, requested?: string): boolean {
  return context.native && context.webOrigin?.replace(/\/$/, '') === 'https://moru.gg' &&
    (!requested?.trim() || requested.trim().replace(/\/$/, '') === 'https://moru.gg');
}

function approvedSite(context: ToolContext): boolean {
  if (context.native) return canUseToken(context);
  const origin = context.webOrigin;
  if (!origin || !/^http:\/\/127\.0\.0\.1:[1-9]\d{0,4}\/?$/.test(origin)) return false;
  try { return new URL(origin).origin === origin.replace(/\/$/, ''); }
  catch { return false; }
}

// The native runner emits the manual OAuth URL on stdout in chunks. It is
// available for explicit copying, never as a saved or visible transcript.
export function manualSignInLink(stdout: string): string | null {
  const end = stdout.indexOf('\n');
  if (end < 0) return null;
  const line = stdout.slice(0, end);
  if (!line.startsWith('https://auth.openai.com/api/accounts/authorize?')) return null;
  try {
    const url = new URL(line);
    if (url.hash || ['access_token', 'refresh_token', 'code', 'id_token_hint', 'login_hint'].some(key => url.searchParams.has(key))) return null;
    return line;
  } catch { return null; }
}

export function prepareNextRun(spec: ToolSpec, draft: ToolDraft) {
  draft.confirmed = false;
  if (spec.stdin === 'secret') draft.stdin = '';
}
type SecretKind = 'apiKeyInput' | 'runKeyInput' | 'tokenInput';
export function secretKind(spec: ToolSpec, draft: ToolDraft, context: ToolContext): SecretKind | null {
  if (spec.stdin !== 'secret') return null;
  if (spec.id === 'publish') return draft.flags.token_stdin && canUseToken(context, draft.text.web) ? 'tokenInput' : null;
  const provider = draft.text.provider?.trim() ?? '';
  if (spec.id === 'llm chat') return context.native && draft.text.base_url?.trim() && provider !== chatgptProvider ? 'runKeyInput' : null;
  if (spec.id === 'auth login') return context.native && isPublicProvider(provider) ? 'apiKeyInput' : null;
  return null;
}

type Consent = 'connect' | 'disconnect' | 'publish' | 'reset' | 'syncGlossary' | 'purge' | 'applyAll' | 'sendLocal' | 'send' | 'sync' | 'write';
export function confirmation(id: string, draft: ToolDraft, context: ToolContext): Consent | null {
  // Translation preflight asks for the final, scanned estimate in the installed app.
  if (id === 'translate' && context.native && !draft.paths.mock) return null;
  if (id === 'auth login') return 'connect';
  if (id === 'auth logout') return 'disconnect';
  if (id === 'publish') return 'publish';
  if (id === 'glossary reset') return 'reset';
  if (id === 'glossary sync') return 'syncGlossary';
  if (id === 'tm purge') return 'purge';
  if (id === 'review apply' && !draft.paths.rows) return 'applyAll';
  if (id === 'llm chat' || id === 'review retranslate' || (id === 'translate' && !draft.paths.mock)) {
    const model = id === 'review retranslate' ? context.reviewModel || chosenJob(id, draft, context)?.model || '' :
      chosenJob(id, draft, context)?.model ?? (draft.text.model || context.translateModel);
    const provider = id === 'llm chat' ? draft.text.provider?.trim() ?? '' : modelProvider(model);
    const base = provider === chatgptProvider ? '' : draft.text.base_url?.trim();
    const local = base ? isLoopbackUrl(base) : isLocalProvider(provider);
    return local ? 'sendLocal' : 'send';
  }
  if (context.native && (id === 'glossary vanilla' || (id === 'glossary select' && !draft.flags.no_vanilla)) && !draft.flags.offline) return 'sync';
  if (['export', 'translate', 'lock merge', 'bench make-pack', 'review apply', 'review undo', 'review export',
       'glossary add', 'glossary remove', 'glossary import', 'tm import', 'tm import-v1'].includes(id) ||
      draft.paths.data_dir || (id === 'scan' && draft.paths.cache_dir) || (id === 'agent run' && draft.paths.session) ||
      ((id === 'glossary export' || id === 'tm export') && draft.paths.out) || (id === 'glossary harvest' && draft.flags.save)) return 'write';
  return null;
}

export function refreshesJobs(id: string, draft: ToolDraft): boolean {
  return !draft.paths.data_dir && hasJobPicker(id);
}

const positionals: Record<string, readonly string[]> = {
  scan: ['modpack_path'], translate: ['modpack'], publish: ['job'],
  'lock show': ['path'], 'lock merge': ['base', 'other'], 'bench make-pack': ['dir'], 'llm chat': ['prompt'],
  'auth login': ['provider'], 'auth logout': ['provider'], 'auth status': ['provider'],
  'glossary add': ['source_term', 'target_term'], 'glossary remove': ['source_term'], 'glossary import': ['csv'],
  'glossary harvest': ['source_file', 'target_file'], 'tm lookup': ['text'], 'tm import': ['file'], 'tm import-v1': ['file'],
  'review replace': ['find', 'replacement'], 'review edit': ['edits'], 'review retranslate': ['rows'], 'review apply': ['preview'],
  'review undo': ['batch'], 'review export': ['out'],
};
export function cliName(id: string): string {
  return id.startsWith('review ') ? `moru review <job> ${id.slice(7)}` : `moru ${id}`;
}
export function cliArgument(id: string, field: ToolField): string | null {
  if (field.name === 'modpack_root') return null;
  if ((id.startsWith('review ') && field.name === 'job') || positionals[id]?.includes(field.name)) return `<${field.name}>`;
  return `--${field.name.replaceAll('_', '-')}`;
}

export function jsonShape(id: string): string {
  switch (id) {
    case 'placeholder protect': return '"…"  /  ["…", "…"]';
    case 'placeholder restore': return '{"text": "…", "translated": "…"}  /  [{…}]';
    case 'batch': return '{"key": "…"}';
    default: return 'JSON';
  }
}

function matchesJson(id: string, value: unknown): boolean {
  const checkRestore = (row: unknown) => typeof row === 'object' && row !== null &&
    'text' in row && typeof row.text === 'string' && 'translated' in row && typeof row.translated === 'string';
  if (id === 'placeholder protect') return typeof value === 'string' || (Array.isArray(value) && value.every(row => typeof row === 'string'));
  if (id === 'placeholder restore') return Array.isArray(value) ? value.every(checkRestore) : checkRestore(value);
  if (id === 'batch') return typeof value === 'object' && value !== null && !Array.isArray(value) &&
    Object.values(value).every(row => typeof row === 'string');
  return true;
}

function isLoopbackUrl(raw: string): boolean {
  return /^http:\/\/(127\.0\.0\.1|\[::1\])(?=[:/]|$)/.test(raw);
}
function safeUrl(raw: string): URL | null {
  if (!/^https?:\/\/[\x21-\x7e]+$/.test(raw) || /[\\%@?#]/.test(raw)) return null;
  try {
    const url = new URL(raw);
    return url.port === '0' ? null : url;
  } catch { return null; }
}
function allowedEndpoint(raw: string, native: boolean): boolean {
  const url = raw.length <= 2048 ? safeUrl(raw) : null;
  if (!url) return false;
  const path = raw.split('://')[1]?.split('/').slice(1) ?? [];
  if (path.some(part => part === '.' || part === '..') || path.slice(0, -1).includes('')) return false;
  if (isLoopbackUrl(raw)) return true;
  const { hostname } = url;
  return native && url.protocol === 'https:' && hostname.includes('.') &&
    !/^[\d.]+$/.test(hostname) && !/\.(localhost|local|internal|onion|home|lan|test|invalid)$/.test(hostname) &&
    hostname.split('.').every(part => /^[a-z\d](?:[a-z\d-]{0,61}[a-z\d])?$/.test(part));
}

export type FormIssue = { field?: string; key: 'missing' | 'invalidJob' | 'invalidNumber' | 'invalidOption' | 'invalidLocale' |
  'sameLocale' | 'invalidModel' | 'invalidModelId' | 'invalidProvider' | 'invalidUrl' | 'invalidJson' | 'invalidSecret' |
  'invalidText' | 'inputTooLong' | 'noCredentialRoute' | 'nativeAccountOnly' | 'nativeModelOnly' | 'localCustom' |
  'publishUnavailable' | 'syncUnavailable' | 'updateToken' | 'sameWeb' | 'tokenUnavailable' };
type Validation = { issue: FormIssue; values?: never; stdin?: never } | { issue?: never; values: ToolValues; stdin: string | null };
const invalid = (key: FormIssue['key'], field?: string): Validation => ({ issue: { key, field } });

// Bounds the desktop runner applies in addition to the CLI's unsigned integer type.
export function numberBounds(tool: string, name: string): readonly [number, number] | null {
  if (tool === 'bench make-pack' && name === 'jars') return [0, 500];
  if (tool === 'translate' && name === 'max_concurrent') return [1, 32];
  if (tool === 'publish' && name === 'curseforge_id') return [1, 2_147_483_647];
  if (tool === 'llm chat' && name === 'max_tokens') return [1, 128_000];
  if ((tool === 'batch' && (name === 'batch_size' || name === 'max_batch_chars')) ||
      (tool === 'glossary mine' && (name === 'max' || name === 'min_count'))) return [1, 1_000_000];
  return null;
}

export function validate(spec: ToolSpec, draft: ToolDraft, context: ToolContext): Validation {
  const { id } = spec;
  const provider = draft.text.provider?.trim() ?? '';
  const base = draft.text.base_url?.trim() ?? '';
  const job = chosenJob(id, draft, context);
  const values: ToolValues = Object.create(null);
  if (id === 'publish' && !approvedSite(context)) return invalid('publishUnavailable');
  if (id === 'glossary sync' && !approvedSite(context)) return invalid('syncUnavailable');
  let argumentBytes = 0;
  for (const field of spec.fields) {
    const { name, kind } = field;
    if (disabledReason(id, name, draft, context)) continue;
    const isRequired = required(spec, field, draft, context);
    if (isPath(kind)) {
      const picked = draft.paths[name];
      if (picked) values[name] = picked.handle;
      else if (isRequired) return invalid('missing', name);
      continue;
    }
    if (kind === 'flag') {
      if (draft.flags[name]) values[name] = true;
      continue;
    }
    if (kind === 'multi_text') {
      const items = (draft.multi[name] ?? []).map(row => row.value.trim()).filter(Boolean);
      if (items.length > patternLimit || items.some(item => encoder.encode(item).length > 1024)) return invalid('inputTooLong', name);
      if (items.some(item => item.includes('\0'))) return invalid('invalidText', name);
      argumentBytes += items.reduce((sum, item) => sum + encoder.encode(item).length + name.length + 4, 0);
      if (items.length) values[name] = items;
      else if (isRequired) return invalid('missing', name);
      continue;
    }
    const raw = draft.text[name] ?? '';
    const bytes = encoder.encode(raw).length;
    if (bytes > 12 * 1024) return invalid('inputTooLong', name);
    if (raw.includes('\0')) return invalid('invalidText', name);
    argumentBytes += bytes + name.length + 4;
    // Find and replace operate on the literal text, including spaces.
    if (id === 'review replace' && (name === 'find' || name === 'replacement')) {
      if (name === 'find' && !raw) return invalid('missing', name);
      values[name] = raw;
      continue;
    }
    const text = raw.trim();
    if (!text && !(id === 'tm lookup' && raw && (name === 'text' || name === 'key'))) {
      if (isRequired && !field.default) return invalid('missing', name);
      continue;
    }
    if (kind === 'number') {
      const [floor, ceiling] = numberBounds(id, name) ?? [0, maxUnsigned];
      if (!/^\d{1,20}$/.test(text) || BigInt(text) < floor || BigInt(text) > ceiling) return invalid('invalidNumber', name);
      values[name] = text;
    } else if (name === 'source' || name === 'target') {
      const locale = asLocale(text);
      if (!/^[a-z0-9_]+$/.test(locale) || (id === 'translate' && locale.length > 32)) return invalid('invalidLocale', name);
      values[name] = locale;
    } else if (name === 'job' || name === 'resume') {
      if (draft.paths.data_dir ? !/^(?!-)[\da-zA-Z_-]{1,120}(?<!-)$/.test(text) : !availableJobs(id, context).some(job => job.id === text)) {
        return invalid('invalidJob', name);
      }
      values[name] = text;
    } else if (name === 'provider') {
      if (!providerPattern.test(text)) return invalid('invalidProvider', name);
      values[name] = text;
    } else if (name === 'model') {
      const left = id === 'llm chat' ? provider : modelProvider(text);
      const right = id === 'llm chat' ? text : text.slice(left.length + 1);
      if ((id !== 'llm chat' && (!text.includes('/') || !providerPattern.test(left))) ||
          !(left === chatgptProvider ? planSlugPattern : modelPattern).test(right)) return invalid(id === 'llm chat' ? 'invalidModelId' : 'invalidModel', name);
      values[name] = text;
    } else if (name === 'web' || name === 'base_url') {
      if (!safeUrl(text) || (name === 'base_url' && !allowedEndpoint(text, context.native))) return invalid('invalidUrl', name);
      if (name === 'web' && (id === 'publish' || id === 'glossary sync') &&
          text.replace(/\/$/, '') !== context.webOrigin?.replace(/\/$/, '')) return invalid('sameWeb', name);
      values[name] = text;
    } else {
      if (field.choices.length && !field.choices.includes(text)) return invalid('invalidOption', name);
      if (id === 'translate' && name === 'minecraft_version' && !/^[a-z\d](?:[a-z\d._ -]{0,62}[a-z\d])?$/i.test(text)) return invalid('invalidText', name);
      if (id === 'publish' && (name === 'name' || name === 'modpack_version') &&
          (/[\u0000-\u001f\u007f-\u009f]/.test(text) || /^[\\/]|^.:/.test(text) ||
           [...text].length > (name === 'name' ? 200 : 100))) return invalid('invalidText', name);
      values[name] = field.choices.length || name === 'minecraft_version' || name === 'modpack_version' || name === 'name' ? text : raw;
    }
  }
  if (argumentBytes > 24 * 1024) return invalid('inputTooLong');
  if (id === 'publish' && draft.flags.token_stdin && !values.token_stdin) return invalid('tokenUnavailable', 'token_stdin');
  if (id === 'publish' && job?.publication && !values.token_stdin) return invalid('updateToken', 'token_stdin');
  if (id === 'translate' && !isResuming(id, draft) && (values.source || 'en_us') === values.target) return invalid('sameLocale', 'target');
  if (id === 'auth login' || id === 'auth logout') {
    if (!context.native) return invalid('nativeAccountOnly', 'provider');
    if (provider !== chatgptProvider && !isPublicProvider(provider)) return invalid('noCredentialRoute', 'provider');
  }
  if (id === 'llm chat') {
    if (provider === 'custom' && !base) return invalid('localCustom', 'base_url');
    if (!context.native && !isLocalProvider(provider) && !(provider === 'custom' && base)) return invalid('nativeModelOnly', 'provider');
    if (provider !== 'custom' && provider !== chatgptProvider && !isLocalProvider(provider) && !isPublicProvider(provider)) {
      return invalid('noCredentialRoute', 'provider');
    }
  }
  if ((id === 'translate' && !draft.paths.mock) || id === 'review retranslate') {
    const model = id === 'review retranslate' ? context.reviewModel || job?.model || '' :
      job?.model ?? (isResuming(id, draft) ? '' : (draft.text.model || context.translateModel).trim());
    if (!context.native && model && !isLocalProvider(modelProvider(model))) return invalid('nativeModelOnly', id === 'translate' ? 'model' : 'job');
  }
  if (spec.stdin === 'json') {
    if (!draft.stdin.trim()) return invalid('missing', 'stdin');
    if (encoder.encode(draft.stdin).length > 4 * 1024 * 1024) return invalid('inputTooLong', 'stdin');
    try { if (!matchesJson(id, JSON.parse(draft.stdin))) return invalid('invalidJson', 'stdin'); }
    catch { return invalid('invalidJson', 'stdin'); }
    return { values, stdin: draft.stdin };
  }
  const secret = secretKind(spec, draft, context);
  if (secret) {
    const stdin = draft.stdin.trim();
    if (!stdin && secret !== 'runKeyInput') return invalid('missing', 'stdin');
    if (stdin && !(secret === 'tokenInput' ? /^[a-f\d]{8}-[a-f\d]{4}-4[a-f\d]{3}-[89ab][a-f\d]{3}-[a-f\d]{12}$/i : /^[!-~]{8,4096}$/).test(stdin)) {
      return invalid('invalidSecret', 'stdin');
    }
    return { values, stdin: stdin || null };
  }
  return { values, stdin: null };
}
