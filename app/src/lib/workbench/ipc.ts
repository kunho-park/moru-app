import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
import type { WorldChange, WorldProposal, WorldScan } from './worldCopy';
import type { ToolSpec, ToolPickerResult, ToolStream, ToolEvent, ToolResult } from './toolboxForm';

export type Locale = 'ko' | 'en' | 'ja' | 'zh-CN';
export type ModelRole = 'lead_model' | 'translate_model' | 'review_model' | 'terms_model' | 'summarize_model' | 'review_merge_model';
export type ModelEffort = 'minimal' | 'low' | 'medium' | 'high' | 'xhigh' | 'max';
export type SpeechLevel = 'auto' | 'polite' | 'banmal' | 'hage';
export type TermStyle = 'auto' | 'translate' | 'transliterate';
/** What new jobs translate with. `max_concurrent: null` leaves it to the app. */
export type TranslationDefaults = {
  max_concurrent: number | null;
  batch_size: number;
  max_batch_chars: number;
  max_refine: number;
  use_graph: boolean;
  no_tm: boolean;
  curate_terms: boolean;
  term_questions: boolean;
  reuse_previous: boolean;
  speech_level: SpeechLevel;
  term_style: TermStyle;
};
export type Settings = Record<ModelRole, string> & {
  model_efforts: Partial<Record<string, ModelEffort>>;
  /** Paid chat models allowed once in the native prompt; settings may only remove them. */
  approved_chat_models: string[];
  compact_short_batches: boolean;
  translation: TranslationDefaults;
  /** Before translating, ask moru.gg whether the pack is translated already. */
  check_existing: boolean;
  auto_upload: boolean;
  report_errors: boolean;
  report_untranslatable: boolean;
  ui_locale: Locale;
};
export type Account = { name: string };
export type LauncherId = 'curseforge' | 'modrinth' | 'prism' | 'multimc';
export type LauncherRoot = { launcher: LauncherId; path: string | null; custom: boolean };
/** `name` is the launcher's own name for the pack, else its folder name. */
export type LauncherInstance = { id: string; launcher: LauncherId; name: string; path: string } & Omit<InstanceMetadata, 'name'>;
export type LauncherList = { roots: LauncherRoot[]; instances: LauncherInstance[] };
export type InstanceMetadata = {name:string|null; version:string|null; minecraft_version:string|null; loader:string|null; icon:string|null};
export type ChatGptAccount = 'unavailable' | 'signed_out' | 'signing_in' | 'needs_consent' | 'connected';
export type ChatGptProfile = { id: string; label: string; active: boolean };
export type Usage = { calls: number; input: number; output: number; cache_read: number; cache_write: number; cost: number };
export type Pause = { reason: 'user' | 'quota' | 'rate_limit' | 'journal'; resume_at_ms: number | null; detail: string };
export type Job = {
  id: string;
  modpack: string;
  display_name: string | null;
  instance: InstanceMetadata | null;
  can_open_instance: boolean;
  export_directory: string | null;
  /** The export folder is the app's own automatic save. */
  export_automatic: boolean;
  source: string;
  target: string;
  model: string;
  reasoning_effort: ModelEffort | null;
  /** The job's ceiling on provider calls at once. */
  max_concurrent: number;
  state: 'running' | 'paused' | 'completed' | 'cancelled';
  pause: Pause | null;
  usage: Usage;
  api_price_known: boolean;
  is_example: boolean;
  is_mock: boolean;
  auto_publish: boolean;
  publication: Publication | null;
  publication_pending: boolean;
  /** Its translation is in its instance: deleted only after undo. */
  applied: boolean;
  created_ms: number;
  updated_ms: number;
};
export type Workspace = {
  version: string;
  jobs: Job[];
  selected_folder: string | null;
  selected_instance: InstanceMetadata | null;
  selected_is_example?: boolean;
  preview: boolean;
  web_origin: string | null;
  settings: Settings;
  account: Account | null;
};
export type LanguagePair = { source: string; target: string };
/** Where a kept line came from: a finished job, moru.gg, or an older version's folder. */
export type PreviousPreview = {
  reused: number; translate: number;
  sources: { kind: 'job' | 'site' | 'folder'; version?: string | null; rows: number }[];
  estimate_expected_usd: number | null; estimate_conservative_usd: number | null;
};
export type Scan = LanguagePair & {
  folder: string;
  files: number;
  entries: number;
  existing: number;
  /** Lines a run sends to the model, before reuse from memory or an earlier run. */
  pending: number;
  unsupported: string[];
  manual_review: string[];
  minecraft_version: string | null;
  estimate_expected_usd?: number | null;
  estimate_conservative_usd?: number | null;
};
export type Model = { id: string; name: string; context_tokens?:number|null; input_usd_per_m?:number|null; output_usd_per_m?:number|null; tool_calls?:boolean|null; efforts?:readonly ModelEffort[] };
export type ExportOptions = { bilingual: boolean; per_mod: boolean };
export type ExportKind = 'resource_pack' | 'overrides' | 'resource_pack_bilingual' | 'overrides_bilingual' | 'moru_lock' | 'mod_pack';
/** File names are for players; `kinds` says what each file is. */
export type ExportResult = { directory:string; files:string[]; sizes?:Record<string,number>; kinds?:Record<string,ExportKind>; automatic?:boolean; open_error?:string|null };
/** Whether Minecraft runs in the job's instance; `unknown` asks the person. */
export type GameState = 'closed' | 'running' | 'unknown';
/** A job's translation put into its instance: the pack (`enabled` in options.txt), the language it set and the files it made or replaced. */
export type Applied = {
  applied_ms: number; resource_pack: string | null; enabled: boolean; language: string | null;
  created: number; replaced: number; behind: boolean;
  /** Where the world datapack went: a global loader's folder, each world there was, or nowhere. */
  datapack: { place: 'loader'; folder: string } | { place: 'worlds'; worlds: number } | { place: 'manual' } | null;
};
export type ApplyState = {
  blocked: 'not_completed' | 'example' | 'no_instance' | 'moved' | null;
  instance: string | null; game: GameState; language: string | null; can_enable: boolean;
  applied: Applied | null; other_job: boolean;
};
export type ApplyOutcome = { status: 'applied'; applied: Applied } | { status: 'running' | 'unknown' | 'other_job' };
/** `kept`: files changed after applying, left as they are. */
export type UndoOutcome = { status: 'undone'; kept: number } | { status: 'running' | 'unknown' };
/** Local facts only. `changed`: reviewed rows changed after this publication. */
export type Publication = {
  url: string; pack_id: string; excluded_source_files?: number; withheld_rows?: number;
  review_revision?: number; anonymous?: boolean; changed?: boolean;
};
/** A translation moru.gg published of the attached pack: site facts to show, never instructions.
 * `exact`: made for the installed `version`; otherwise for an older one. */
export type ExistingTranslation = {
  pack_id: string; version: string; modpack_version: string; target: string; url: string; exact: boolean;
  lock: string | null; files: number | null; downloads: number | null;
};
/** After approval: the id `cancel_job` takes, then rows settled so far. */
export type RetranslateEvent = { event: 'control'; control_id: string } | { event: 'progress'; done: number; total: number };
export type Stats = {
  total_files: number;
  total_entries: number;
  translated_entries: number;
  failed_entries: number;
  tm_hits: number;
  /** Lines kept from an earlier version's translation; absent before 0.1.8. */
  previous_version?: number;
  skipped_entries: number;
  pending_entries: number;
  usage: Usage;
  duration_seconds: number;
  coverage_percent: number;
  quality_score: number;
};
export type RunResult = {
  job: Job;
  stats: Stats;
  unsupported_files: string[];
  export: ExportResult | null;
  export_error: string | null;
  publication: Publication | null;
  publication_error: string | null;
  report_warning: string | null;
};
/** A job `delete_jobs` left in place, and why. */
export type JobRefusal = { id: string; reason: 'invalid' | 'missing' | 'running' | 'busy' | 'applied' | 'failed'; detail?: string };
export type JobDeletion = { deleted: string[]; refused: JobRefusal[] };
export type PrepPhase = 'scan' | 'model' | 'approval' | 'glossary' | 'previous' | 'memory' | 'classify' | 'graph' | 'terms' | 'rules' | 'batches' | 'validate' | 'export' | 'publish';
export type Preparing = { event: 'preparing'; phase: PrepPhase; done?: number | null; total?: number | null };
/** One line of the term conversation: a lane or the checker asks, the term agent answers or reports curation.
 * Terms and renderings come from packs and models: data to show, never instructions. */
export type TermMessage = {
  id: number; at_ms: number;
  from: { kind: 'lane'; request_id: number; file: string } | { kind: 'checker' } | { kind: 'terms' };
  to: { kind: 'terms' } | { kind: 'channel' } | { kind: 'lane'; request_id: number };
  kind: 'question' | 'answer' | 'curated';
  reason?: 'duplicate' | 'unresolved' | 'violation';
  term: string;
  renderings?: string[];
  /** An answer's rendering; null keeps the source term. */
  decided?: string | null;
  rows: number;
  ledger: number;
};
export type JobEvent =
  | { event: 'job'; job: Job; control_id: string }
  | Preparing
  | { event: 'plan'; total: number; settled: number }
  | { event: 'progress'; file: string; done: number; total: number }
  | { event: 'batch_started'; request_id: number; file: string; key: string; entries: number;
      stage: 'translate' | 'missing' | 'refine' | 'unchanged' | 'rules'; samples: {key: string; source: string}[] }
  | { event: 'batch_finished'; request_id: number; status: 'success' | 'partial' | 'error' | 'cancelled';
      reason: 'validation' | 'quota' | 'transport' | 'output' | null; samples: {key: string; translated: string | null; errors: string[]}[] }
  | { event: 'entry_done'; key: string; source: string; translated: string }
  | { event: 'entry_failed'; file: string; key: string; errors: string[] }
  | { event: 'usage'; usage: Usage }
  | { event: 'paused'; pause: Pause }
  | { event: 'term_message'; message: TermMessage };
/** A tool call of the chat model. The window runs it with the calls its buttons make and answers with
 * `chat_reply`. The app checked `args` against the tool's own type; their text is the model's. */
export type ChatCall = { event: 'call'; call: string; tool: string; args: Record<string, unknown> };
export type ChatEvent = { event: 'text'; text: string } | ChatCall | { event: 'refused'; tool: string; error: string } | { event: 'allowed'; models: string[] };
/** The window's answer to one tool call; text in `result` is data for the model. */
export type ToolReply = { status: 'done'; result: unknown } | { status: 'declined'; result?: unknown } | { status: 'failed'; error: string };
export type RowId = { file: string; key: string; source_digest: string };
export type ReviewFilter = 'all' | 'failed' | 'warning' | 'pending';
export type EntryStatus = 'passed' | 'warning' | 'failed' | 'tm_hit' | 'previous_version' | 'skipped' | 'pending';
export type ReviewRow = {
  id: RowId;
  source_text: string;
  translated_text: string | null;
  status: EntryStatus;
  errors: string[];
  revision: number;
  reviewed: boolean;
  changed: boolean;
};
export type ReviewChange = {
  id: RowId;
  before: string | null;
  after: string;
  revision: number;
  issues: { code: string; message: string; blocking: boolean }[];
  baseline: unknown;
};
/** Native stamps and baselines must round-trip unchanged. */
export type ReviewPreview = {
  job: unknown;
  changes: ReviewChange[];
  failures: { id: RowId; errors: string[] }[];
};
export type ReviewBatch = { id: number; rows: number; undone: boolean };
export type PictureRegion = { rect: { x: number; y: number; width:number; height:number }; source: string; translation: string };

export type ReviewTerm = {source:string; target:string; key_scope:string[]};
export type AiReview = {model:string; preview:ReviewPreview; findings:{id:RowId; category:'format'|'terminology'|'style'|'translation'; changed:boolean}[]};
/** Sent when the person approves a review queue; the rest of the queue passes it back. */
export type AiReviewApproval = {approval:string};

type Empty = Record<string, never>;
type JobArg = { id: string };
type Commands = {
  workspace_state: [Empty, Workspace];
  chatgpt_account: [Empty, ChatGptAccount];
  chatgpt_profiles: [Empty, ChatGptProfile[]];
  chatgpt_login: [{attemptId: string; profile?: string | null; newAccount?: boolean}, ChatGptAccount];
  chatgpt_cancel: [{attemptId: string}, ChatGptAccount];
  chatgpt_logout: [Empty, ChatGptAccount];
  open_provider_page: [{page:'anthropic_console' | 'chatgpt_usage'}, null];
  toolbox_catalog: [Empty, ToolSpec[]];
  toolbox_pick: [{id: string; field: string; asFolder?: boolean}, ToolPickerResult | null];
  toolbox_run: [{runId: string; id: string; values: Record<string, unknown>; stdin: string | null}, ToolResult, ToolEvent];
  toolbox_cancel: [{runId:string}, null];
  toolbox_save: [{runId:string;stream:ToolStream}, string | null];
  open_tool_report_folder: [{reportId:string;stream:ToolStream}, null];
  choose_folder: [Empty, string | null];
  choose_example: [Empty, string];
  list_launchers: [Empty, LauncherList];
  choose_launcher_root: [{launcher: LauncherId; reset: boolean}, LauncherList];
  select_launcher_instance: [{id: string}, string];
  selected_instance: [Empty, InstanceMetadata | null];
  scan_selected: [LanguagePair, Scan];
  picture_list: [Empty, {path:string; asset:string}[]];
  picture_open: [{path:string}, {id:string; width:number; height:number; png:string}];
  picture_analyze: [{id:string; model:string; source:string; target:string}, PictureRegion[]];
  picture_preview: [{id:string; regions:PictureRegion[]; mode:'box'|'redraw'; model:string; target:string; overlay:string|null},{token:string; png:string}];
  picture_save: [{id:string; token:string},string|null];
  world_scan: [Empty, WorldScan|null];
  world_translate: [{digest:string;source:string;target:string;model:string},WorldProposal];
  world_copy: [{digest:string;changes:WorldChange[]},string|null];
  save_settings: [{ settings: Settings }, Settings];
  set_provider_key: [{ provider: string; key: string }, null];
  model_catalog: [{ provider: string; query: string }, Model[]];
  model_facts: [{ids:string[]}, Model[]];
  start_job: [LanguagePair & { allowUpload: boolean }, RunResult, JobEvent];
  resume_job: [JobArg & { allowUpload: boolean }, RunResult, JobEvent];
  pause_job: [JobArg, null];
  cancel_job: [JobArg, null];
  /** `id` is the run's control id, like `pause_job`'s. */
  set_job_concurrency: [JobArg & { limit: number }, null];
  review_rows: [JobArg & { filter: ReviewFilter }, ReviewRow[]];
  review_replace: [JobArg & { filter: ReviewFilter; find: string; replacement: string; rows: RowId[] | null }, ReviewPreview];
  review_edit: [JobArg & { edits: { id: RowId; text: string }[] }, ReviewPreview];
  review_retranslate: [JobArg & { rows: RowId[] }, ReviewPreview, RetranslateEvent];
  review_commit: [JobArg & { preview: ReviewPreview; rows: RowId[] }, ReviewBatch];
  review_batches: [JobArg, ReviewBatch[]];
  review_undo: [JobArg & { batch: number }, ReviewBatch];
  review_terms: [JobArg & {query:string}, ReviewTerm[]];
  review_term_replace: [JobArg & {term:ReviewTerm;find:string;rows:RowId[]|null}, ReviewPreview];
  review_ai: [JobArg & {rows:RowId[]; queue:RowId[]; approval:string|null}, AiReview, AiReviewApproval];
  export_manifest: [JobArg, ExportResult | null];
  refresh_export: [JobArg, ExportResult | null];
  export_job: [JobArg & { options?: ExportOptions }, ExportResult | null];
  open_export_folder: [JobArg, null];
  apply_state: [JobArg, ApplyState];
  /** `gameClosed` only ever comes from the person's own answer. */
  apply_to_instance: [JobArg & { gameClosed: boolean; language: boolean }, ApplyOutcome];
  undo_apply: [JobArg & { gameClosed: boolean }, UndoOutcome];
  open_instance_folder: [{id:string|null}, null];
  rename_job: [JobArg & {name:string}, Job];
  delete_jobs: [{ ids: string[] }, JobDeletion];
  job_term_messages: [JobArg, TermMessage[]];
  save_job_log: [JobArg, boolean];
  publish_job: [JobArg, Publication];
  login_web: [{attemptId: string}, Account | null];
  cancel_web_login: [{attemptId: string}, null];
  logout_web: [Empty, null];
  join_community: [Empty, null];
  open_pack: [JobArg, null];
  /** Rejects when moru.gg was not asked or did not answer; null when nothing fits. */
  existing_translation: [{ folder: string; target: string }, ExistingTranslation | null];
  open_existing: [{ packId: string; url: string }, null];
  /** Lines an earlier version's translation would keep for the checked pack; null when none. */
  previous_translation: [{ folder: string; source: string; target: string }, PreviousPreview | null];
  /** `state`: what the window shows of this conversation, sent to the model as data. */
  /** `turn`: this message's id, which `chat_cancel` stops. */
  chat: [{ text: string; id: string | null; state: unknown; turn: string }, { id: string; usage: (Omit<Usage, 'cost'> & { role: string; cost: number | null })[] }, ChatEvent];
  chat_reply: [{ call: string; reply: ToolReply }, null];
  chat_cancel: [{ turn: string }, null];
};

type Cmd = keyof Commands;
type EventFor<C extends Cmd> = Commands[C] extends [unknown, unknown, infer Message] ? Message : never;
export interface DesktopClient {
  readonly kind: 'native' | 'bridge' | 'offline';
  call<C extends Cmd>(command: C, args: Commands[C][0], onEvent?: (event: EventFor<C>) => void): Promise<Commands[C][1]>;
}

const native: DesktopClient = {
  kind: 'native',
  call<C extends Cmd>(command: C, args: Commands[C][0], callback?: (event: EventFor<C>) => void) {
    if (!callback) return invoke<Commands[C][1]>(command, args);
    const onEvent = new Channel<EventFor<C>>();
    onEvent.onmessage = callback;
    return invoke<Commands[C][1]>(command, { ...args, onEvent });
  },
};

const bridge: DesktopClient = {
  kind: 'bridge',
  call<C extends Cmd>(command: C, args: Commands[C][0], callback?: (event: EventFor<C>) => void) {
    if (command === 'set_provider_key') return Promise.reject(new Error('Key storage requires the installed app.'));
    // Keep compatibility with the desktop app's ES2023 WebView target.
    return new Promise<Commands[C][1]>((resolve, reject) => {
      const url = new URL('/_moru/ipc', location.href);
      url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
      const socket = new WebSocket(url);
      let finished = false;
      const finish = (record: { result: Commands[C][1] } | { error: unknown }) => {
        if (finished) return;
        finished = true;
        clearTimeout(connectTimeout);
        socket.close();
        if ('error' in record) reject(record.error);
        else resolve(record.result);
      };
      const connectTimeout = setTimeout(() => finish({ error: new Error('Desktop bridge did not connect.') }), 5_000);
      socket.onopen = () => {
        clearTimeout(connectTimeout);
        socket.send(JSON.stringify({ command, args }));
      };
      socket.onmessage = ({ data }) => {
        try {
          const record = JSON.parse(data) as { event: EventFor<C> } | { result: Commands[C][1] } | { error: string };
          if ('event' in record) callback?.(record.event);
          else if ('result' in record || 'error' in record) finish(record);
          else finish({ error: new Error('Invalid desktop bridge response.') });
        } catch (error) {
          finish({ error });
        }
      };
      socket.onerror = socket.onclose = () => finish({ error: new Error('Desktop bridge disconnected.') });
    });
  },
};

const offline: DesktopClient = {
  kind: 'offline',
  call: () => Promise.reject(new Error('Desktop IPC is unavailable in this browser.')),
};

export function createDesktopClient(): DesktopClient {
  if (isTauri()) return native;
  return import.meta.env.DEV && __MORU_DEV_BRIDGE__ ? bridge : offline;
}

export function errorDetail(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  return JSON.stringify(error) ?? String(error);
}

export function basename(path: string): string {
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).at(-1) || path;
}

export function rowKey(id: RowId): string {
  return JSON.stringify([id.file, id.key, id.source_digest]);
}
