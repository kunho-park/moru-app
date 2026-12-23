import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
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
  /** 예산 상한 for paid jobs in US dollars; `null` is 견적만큼, the start confirm's conservative estimate. */
  budget_usd: number | null;
  /** 느긋하게 · 배치 API: new jobs send their lane calls to the provider's batch endpoint where the route has one. */
  slow: boolean;
  /** Mods every new job leaves out, by declared id. */
  skip_mods: string[];
  /** Paused by a limit that lifts by itself, a job goes on without being asked. */
  auto_resume: boolean;
};
/** A role's saved assignments; an empty model is the role's default. */
export type SavedPreset = { roles: Partial<Record<ModelRole, string>>; fallbacks: Partial<Record<ModelRole, string[]>> };
export type BuiltInPreset = 'cheap' | 'balanced' | 'quality' | 'local_only';
export type PresetChoice = { built_in: BuiltInPreset } | { saved: string };
/** What answers now: providers with a saved key, the models each sign-in lists, running local runners' models.
 * `claude_code_billed`: somebody pays for each of Claude Code's answers. */
export type Connections = {
  keys: string[]; chatgpt: string[]; codex: string[]; claude_code: string[]; claude_code_billed: boolean; local: [string, string[]][];
};
export type Settings = Record<ModelRole, string> & {
  /** Up to two models a role moves to, in order, when its own model's route fails. */
  fallbacks?: Partial<Record<ModelRole, string[]>>;
  presets?: Record<string, SavedPreset>;
  /** The chat's own compaction point in tokens; absent compacts at half the window. */
  compaction?: Partial<Record<ModelRole, number>>;
  model_efforts: Partial<Record<string, ModelEffort>>;
  /** Paid chat models allowed once in the native prompt; settings may only remove them. */
  approved_chat_models: string[];
  /** An OpenAI-compatible server's base URL (`custom/<model>`); only `set_custom_server` changes it. */
  custom_server: string;
  /** The Claude Code the person picked, empty to find one; only `claude_choose` changes it. */
  claude_path?: string;
  compact_short_batches: boolean;
  translation: TranslationDefaults;
  /** Before translating, ask moru.gg whether the pack is translated already. */
  check_existing: boolean;
  auto_upload: boolean;
  /** Signed in, a publication also shares each identified mod's own pack. */
  share_mods: boolean;
  report_errors: boolean;
  report_untranslatable: boolean;
  /** Offer moru.gg's shared glossary the job's recurring terms and the readings set in review. */
  propose_terms: boolean;
  ui_locale: Locale;
};
export type Account = { name: string };
export type LauncherId = 'curseforge' | 'modrinth' | 'prism' | 'multimc';
export type LauncherRoot = { launcher: LauncherId; path: string | null; custom: boolean };
/** `name` is the launcher's own name for the pack, else its folder name. */
export type LauncherInstance = { id: string; launcher: LauncherId; name: string; path: string } & Omit<InstanceMetadata, 'name'>;
export type LauncherList = { roots: LauncherRoot[]; instances: LauncherInstance[] };
export type InstanceMetadata = {name:string|null; version:string|null; minecraft_version:string|null; loader:string|null; icon:string|null;
  /** A Minecraft map, not a modpack. */
  map?: boolean};
export type ChatGptAccount = 'unavailable' | 'signed_out' | 'signing_in' | 'needs_consent' | 'connected';
export type ChatGptProfile = { id: string; label: string; active: boolean };
/** ChatGPT by the sign-in Codex uses, which every plan includes. `expired`: ChatGPT no longer renews it. `unsaved`: the
 * renewed sign-in could not be kept and works until the app closes. */
export type CodexAccount = {
  state: 'unavailable' | 'signed_out' | 'signing_in' | 'expired' | 'connected'; email: string | null; plan: string | null; unsaved: boolean;
};
/** What the person does next: the sign-in page is open in the browser, or `code` goes in at `url`, on any device. */
export type CodexStep = { step: 'browser' } | { step: 'device'; url: string; code: string };
/** Claude by the Claude Code on this computer, which keeps its own sign-in. */
export type ClaudeAccount = {
  state: 'unavailable' | 'not_installed' | 'too_old' | 'signed_out' | 'signing_in' | 'ready' | 'failed';
  version: string | null;
  /** The first version moru works with. */
  minimum: string;
  path: string | null;
  email: string | null;
  organization: string | null;
  plan: string | null;
  /** Who pays: the person's plan, or `organization` for each answer. */
  pays: 'plan' | 'usage' | null;
  /** How it signed in, in Claude Code's own word. */
  method: string | null;
  /** Environment variables that would have picked another account; not used. */
  ignored: string[];
  detail: string | null;
};
/** Claude Code opened its sign-in page in the browser. */
export type ClaudeStep = { step: 'browser' };
const signInCauses = ['denied', 'timed-out', 'cancelled', 'browser', 'in-use', 'keychain', 'storage', 'network', 'unverified', 'clock',
  'not-eligible', 'model', 'wrong-account', 'expired', 'consent', 'changed', 'busy', 'unrevoked', 'not-installed', 'too-old', 'failed'] as const;
/** Why a sign-in ended without an account, or its account cannot be used; `cancelled` is the person's own doing. */
export type SignInCause = typeof signInCauses[number];
/** What moru suggests a model for among its provider's; `long_chat` is a chat that grows long. */
export type ModelUse = 'translate_model' | 'lead_model' | 'long_chat' | 'review_model';
export type Usage = { calls: number; input: number; output: number; cache_read: number; cache_write: number; cost: number };
/** `quota` reopens by itself, `rate_limit` is per-minute throttling that never let up, `credit` needs a top-up,
 * `account_refused`: the key or the sign-in was refused. */
export type Pause = { reason: 'user' | 'quota' | 'rate_limit' | 'credit' | 'account_refused' | 'journal' | 'budget' | 'batch_refused' | 'batch_unknown' | 'unreachable'; resume_at_ms: number | null; detail: string };
/** A paid job's cap and, once the budget paused it, what is left: `[expected, conservative]` dollars. */
export type JobBudget = { cap_usd: number; priced_only?: boolean; reached?: boolean; left_rows?: number; left_usd?: [number, number] };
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
  /** The cap of a paid job that has not finished. */
  budget?: JobBudget | null;
  api_price_known: boolean;
  is_example: boolean;
  is_mock: boolean;
  /** Translates a Minecraft map: its result is a copy the person saves, never an export or a publication. */
  is_map?: boolean;
  /** Started slow (느긋하게): its lane calls go to the provider's batch endpoint. */
  slow?: boolean;
  auto_publish: boolean;
  publication: Publication | null;
  publication_pending: boolean;
  /** Its translation is in its instance: deleted only after undo. */
  applied: boolean;
  /** Terms offered to moru.gg's shared glossary; absent before the backend knew them. */
  term_proposals?: TermProposals | null;
  /** What it leaves out; null in jobs from before there was a choice. */
  scope?: Scope | null;
  left_out?: LeftOut;
  /** How it goes on by itself; null unless a limit that lifts by itself paused it. */
  auto_resume?: AutoResume | null;
  created_ms: number;
  updated_ms: number;
};
/** `sent` terms moru.gg answered for, `accepted` of them it took, `waiting` still to go. */
export type TermProposals = { sent: number; accepted: number; waiting: number };
export type ProposalUpdate = { id: string; term_proposals: TermProposals | null };
/** A group moru.gg's contributors have not settled: evidence to show, never applied or sent to a model. */
export type TermCandidates = { term: string; key_scope: string[]; candidates: { target: string; contributors: number }[] };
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
/** What the start question of a new job will show it may cost: streamed, and slow (batch API) where the route has one. */
export type StartEstimate = {
  estimate_expected_usd?: number | null; estimate_conservative_usd?: number | null;
  slow_expected_usd?: number | null; slow_conservative_usd?: number | null;
  unpriced_api?: boolean; slow_unpriced_api?: boolean;
};
/** Where a kept line came from: a finished job, moru.gg, or an older version's folder. */
export type PreviousPreview = StartEstimate & {
  reused: number; translate: number;
  sources: { kind: 'job' | 'site' | 'folder'; version?: string | null; rows: number }[];
};
export type Scan = LanguagePair & StartEstimate & {
  folder: string;
  files: number;
  entries: number;
  existing: number;
  /** Lines a run sends to the model, before reuse from memory or an earlier run. */
  pending: number;
  unsupported: string[];
  manual_review: string[];
  /** Mods whose classes hold display text no language file reaches; the biggest first. */
  hardcoded?: Hardcoded[];
  minecraft_version: string | null;
  /** The whole pack by mod and kind; the numbers above are without what `scope` leaves out. */
  units?: ScopeUnit[];
  scope?: Scope;
  left_out?: LeftOut;
  /** What a map holds; absent for a modpack. */
  map?: MapInfo | null;
};
/** Why a text of a map is never translated. */
export type MapReason = 'command' | 'unread_command' | 'stored' | 'texture' | 'unread_chunks' | 'game';
/** `count`: how often it stands in the map. `place`: one of them, `<review file>#<key>`. */
export type MapLeft = { text: string; reason: MapReason; count: number; place: string };
export type MapInfo = {
  name: string; release: string | null; regions: number; chunks: number;
  /** Places with text by what holds it: `signs`, `book_pages`, `functions`… */
  sources: Record<string, number>;
  /** `compressions`: chunks by a compression only a mod or a server knows. */
  unreadable: { compressions: Record<string, number>; damaged_chunks: number; files: string[] };
  /** Names and texts that stay whatever is translated. */
  left: MapLeft[];
};
/** A translated copy of a map. `directory`: the folder that opens — the copy, or the one its zip is in.
 * `withheld`: rows to fix in review; `left`: texts the map keeps whatever is translated. */
export type MapCopy = {
  directory: string; path: string; zip: boolean; translated: number; withheld: Withheld; left: MapLeft[]; open_error: string | null;
};
export type Model = { id: string; name: string; context_tokens?:number|null; input_usd_per_m?:number|null; output_usd_per_m?:number|null; tool_calls?:boolean|null; efforts?:readonly ModelEffort[]; recommended?:readonly ModelUse[] };
export type ExportOptions = { bilingual: boolean; per_mod: boolean };
export type ExportKind = 'resource_pack' | 'overrides' | 'resource_pack_bilingual' | 'overrides_bilingual' | 'moru_lock' | 'mod_pack';
/** What a delivery leaves in the source language. A row opens in review; a file's `reason` is about the
 * file itself, and its translated rows stay behind with it. */
export type WithheldRow = { id: RowId; status: 'failed' | 'pending'; reasons: string[] };
export type WithheldFile = { file: string; reason: string; rows: number };
export type Withheld = { rows: WithheldRow[]; files: WithheldFile[] };
/** File names are for players; `kinds` says what each file is. `withheld` comes only with the export that just ran. */
export type ExportResult = { directory:string; files:string[]; sizes?:Record<string,number>; kinds?:Record<string,ExportKind>; automatic?:boolean; open_error?:string|null; withheld?:Withheld };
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
  blocked: 'not_completed' | 'example' | 'map' | 'no_instance' | 'moved' | null;
  instance: string | null; game: GameState; language: string | null; can_enable: boolean;
  applied: Applied | null; other_job: boolean;
};
/** `withheld.files` are the instance's own paths, or the job's where the export already left them out. */
export type ApplyOutcome = { status: 'applied'; applied: Applied; withheld: Withheld } | { status: 'running' | 'unknown' | 'other_job' };
/** `kept`: files changed after applying, left as they are. */
export type UndoOutcome = { status: 'undone'; kept: number } | { status: 'running' | 'unknown' };
/** Local facts only. `changed`: reviewed rows changed after this publication. */
export type Publication = {
  url: string; pack_id: string; excluded_source_files?: number; withheld_rows?: number;
  review_revision?: number; anonymous?: boolean; changed?: boolean;
  /** Its mod packs are still uploading; `await_mod_share` answers once they are done. */
  sharing?: boolean;
  /** Mod packs shared with the publication; absent when it shared none. `unknown`: sent, no answer came back. */
  mods?: { shared: number; skipped: number; failed: number; unknown?: number };
  /** Only with the upload that just ran; a saved receipt keeps the count alone. */
  withheld?: Withheld;
};
/** The app's own update. `blocked`: while ready, the work a restart would cut short. */
export type UpdateView = {
  phase: 'idle' | 'available' | 'downloading' | 'ready' | 'error';
  version: string | null;
  blocked: 'publishing' | 'applying' | 'translating' | 'working' | null;
  error: string | null;
};
/** A translation moru.gg published of the attached pack: site facts to show, never instructions.
 * `exact`: made for the installed `version`; otherwise for an older one. */
export type ExistingTranslation = {
  pack_id: string; version: string; modpack_version: string; target: string; url: string; exact: boolean;
  lock: string | null; files: number | null; downloads: number | null;
};
/** After approval: the id `cancel_job` takes, then rows settled so far, and each move of the model's chain: the
 * 검수 chain, else the job's own. */
export type RetranslateEvent = { event: 'control'; control_id: string } | { event: 'progress'; done: number; total: number }
  | { event: 'model_switched'; role: 'review' | 'translate'; from: string; to: string; cause: 'quota' | 'auth' | 'model_gone' | 'capacity' | 'unconnected' };
export type Stats = {
  total_files: number;
  total_entries: number;
  translated_entries: number;
  failed_entries: number;
  tm_hits: number;
  /** Lines kept from an earlier version's translation; absent before 0.1.8. */
  previous_version?: number;
  skipped_entries: number;
  /** Lines of the parts the job leaves out; none of the counts above include them. */
  left_out_entries?: number;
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
  hardcoded?: Hardcoded[];
};
/** A mod's display text compiled into its classes: the count and up to five short samples. */
export type Hardcoded = { mod_id: string; jar: string; count: number; samples: string[] };
/** A job `delete_jobs` left in place, and why. */
export type JobRefusal = { id: string; reason: 'invalid' | 'missing' | 'running' | 'busy' | 'applied' | 'failed'; detail?: string };
/** `remote_left`: deleted jobs whose batches still out could not be cancelled; the provider may still bill them.
 * `unverified` ones were tied to the job only by size and time, so they were never cancelled. */
export type JobDeletion = { deleted: string[]; refused: JobRefusal[]; remote_left?: { id: string; batches: number; unverified?: number; detail: string }[] };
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
/** A run's pack is published; its mod packs may still be uploading (`publication.sharing`). */
export type PublicationEvent = { event: 'publication'; publication: Publication };
export type JobEvent =
  | { event: 'job'; job: Job; control_id: string }
  | Preparing
  | { event: 'plan'; total: number; settled: number }
  | { event: 'progress'; file: string; done: number; total: number }
  | { event: 'batch_started'; request_id: number; file: string; key: string; entries: number;
      stage: 'translate' | 'missing' | 'refine' | 'unchanged' | 'rules'; samples: {key: string; source: string}[] }
  | { event: 'batch_finished'; request_id: number; status: 'success' | 'partial' | 'error' | 'cancelled';
      reason: 'validation' | 'quota' | 'credit' | 'account_refused' | 'budget' | 'transport' | 'output' | null; samples: {key: string; translated: string | null; errors: string[]}[] }
  | { event: 'entry_done'; key: string; source: string; translated: string }
  | { event: 'entry_failed'; file: string; key: string; errors: string[] }
  | { event: 'usage'; usage: Usage }
  | { event: 'paused'; pause: Pause }
  | { event: 'term_message'; message: TermMessage }
  /** A model chain moved to its next model for the rest of the run. */
  | { event: 'model_switched'; role: 'translate' | 'terms'; from: string; to: string; cause: 'quota' | 'auth' | 'model_gone' | 'capacity' }
  /** Slow mode's batches at the provider, and when the oldest went out (Unix ms). */
  | { event: 'remote_batches'; batches: number; since_ms: number | null }
  /** Whether calls wait for budget room: holds are out and the cap is near. */
  | { event: 'budget_wait'; waiting: boolean }
  | { event: 'submit_wait'; until_ms: number | null }
  /** The provider's rate limit slowed the run: calls go again at `until_ms`, `at_once` at a time. */
  | { event: 'throttled'; until_ms: number | null; at_once: number }
  /** A stopped run left batches tied to the job only by size and time running, never cancelled. */
  | { event: 'remote_unverified'; batches: number };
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
  /** The glossary reading a term replacement applies. */
  term?: ReviewTerm;
};
export type ReviewBatch = { id: number; rows: number; undone: boolean };
export type PictureRegion = { rect: { x: number; y: number; width:number; height:number }; source: string; translation: string };

export type ReviewTerm = {source:string; target:string; key_scope:string[]};
/** What AI review found, a run's or all that was kept. `rows`: the rows a reviewer answered for, suggestion or not.
 * `switches`: the models the reviewer's chain, then the merge model's, moved to since the run before, oldest first. */
export type AiReview = {model:string; merge_model:string|null; merge_error:string|null; rows:RowId[]; preview:ReviewPreview; findings:{id:RowId; category:'format'|'terminology'|'style'|'translation'; changed:boolean}[];
  switches:{role:'review'|'review_merge'; from:string; to:string; cause:'quota'|'auth'|'model_gone'|'capacity'|'unconnected'}[]};
/** A review queue under way, once it is approved: `control_id` is what `pause_job` (calls already out come back) and
 * `cancel_job` (they are dropped) take; `found` is a run that ended and was kept. */
export type AiReviewEvent =
  | { event: 'control'; control_id: string }
  | { event: 'progress'; done: number; total: number; failed: number; usage: Usage }
  | { event: 'found'; review: AiReview }
  | { event: 'throttled'; until_ms: number | null; at_once: number };
/** `left`: rows nothing was sent for. `stopped`: what ended the queue early; null when the person did, or nothing. */
export type AiReviewEnd = { reviewed: number; failed: number; left: number; usage: Usage; stopped: Pause | null };

/** What a file's text is for. */
export type TextKind = 'language' | 'quests' | 'books' | 'scripts' | 'menus' | 'data' | 'world';
/** What a job leaves out: mods by declared id, kinds of text, and scan paths, where one ending in `/` is everything
 * below it. Everything else in the pack is translated, also what an update adds. */
export type Scope = { mods?: string[]; kinds?: TextKind[]; files?: string[] };
export type ScopeFile = { path: string; kind: TextKind; lines: number; existing: number };
/** A mod jar, one of the pack's own folders and archives, or one list of a map, with the text in it. `root` starts the
 * scan path of each of its `files`; `ids` is empty for all but mods. `lines` a run would translate, `existing` ones are in the
 * target language already, and `existing` of the unit says where from: beside the source, a resource pack, a folder
 * the game loads, or the source file itself. */
export type ScopeUnit = {
  ids: string[]; root: string; name: string | null; files: ScopeFile[];
  existing: { from: 'shipped' | 'pack' | 'folder' | 'in_place'; name?: string; lines: number }[];
};
export type LeftOut = { files: number; lines: number };
export type ScopePreview = StartEstimate & Pick<Scan, 'files' | 'entries' | 'existing' | 'pending'> & {
  scope: Scope; left_out: LeftOut; previous: PreviousPreview | null;
};
/** `pending`: lines a resumed run would send with this choice. */
export type JobScope = { scope: Scope; units: ScopeUnit[]; left_out: LeftOut; pending: number };
/** `at_ms`: when it goes on by itself (Unix ms); null while it is off or waits for the person. `probing`: the provider
 * named no time, so that is when it asks again. `needs_approval`: the run would go past what was approved, so the
 * person resumes it once. `error`: why the last try never reached the provider. */
export type AutoResume = { on: boolean; at_ms: number | null; probing: boolean; needs_approval: boolean; error: string | null };
/** A job going on by itself: its run from the start once a call got through, then how it ended; `waiting`: nothing
 * got through and the job waits as before. */
export type AutoEvent =
  | { event: 'run'; id: string; message: JobEvent | PublicationEvent }
  | { event: 'done'; id: string; result: RunResult }
  | { event: 'failed'; id: string; error: string }
  | { event: 'waiting'; job: Job };

/** The recipe a translation follows, by the fast and the strong model of the person's AI: the fast one does it all and
 * reviewers read what checks flagged; the strong one settles names and reviews every line; or it does it all. */
export type Preset = 'quick' | 'balanced' | 'best';
/** An AI that can translate, as this computer has it. `kind`: who pays; `account`: who is signed in, or the
 * organization that is billed. `models`: what presets use, when it is `ready`. */
export type AiConnection = {
  provider: string;
  kind: 'plan' | 'key' | 'local';
  state: 'ready' | 'signed_out' | 'expired' | 'not_installed' | 'too_old' | 'needs_consent' | 'offline' | 'failed';
  account: string | null;
  detail: string | null;
  models: { fast: string; strong: string } | null;
};
/** What a job waits for that only the person can put right: a price nobody showed them, the cap that was reached, the
 * AI's credit or sign-in, a model that is gone, the pack's folder, another version of the pack, nothing left to
 * translate, a refused batch, a full disk, or a run that failed again and again. */
export type JobNeed = 'approval' | 'budget' | 'credit' | 'sign_in' | 'model' | 'folder' | 'version' | 'nothing' | 'batch' | 'disk' | 'trouble';

/** Where a provider's API account is topped up (`billingPage`). */
export type BillingPage = `${'anthropic' | 'deepseek' | 'google' | 'groq' | 'huggingface' | 'openai' | 'openrouter' | 'together' | 'xai' | 'zai'}_billing`;

type Empty = Record<string, never>;
type JobArg = { id: string };
type Commands = {
  workspace_state: [Empty, Workspace];
  chatgpt_account: [Empty, ChatGptAccount];
  chatgpt_profiles: [Empty, ChatGptProfile[]];
  chatgpt_login: [{attemptId: string; profile?: string | null; newAccount?: boolean}, ChatGptAccount];
  chatgpt_cancel: [{attemptId: string}, ChatGptAccount];
  chatgpt_logout: [Empty, ChatGptAccount];
  codex_account: [Empty, CodexAccount];
  /** `device` asks for a code; without it a code still comes when the browser cannot come back to the app. */
  codex_login: [{attemptId: string; device?: boolean}, CodexAccount, CodexStep];
  codex_cancel: [{attemptId: string}, CodexAccount];
  codex_logout: [Empty, CodexAccount];
  claude_account: [Empty, ClaudeAccount];
  claude_login: [{attemptId: string}, ClaudeAccount, ClaudeStep];
  claude_cancel: [{attemptId: string}, ClaudeAccount];
  /** The person points at the program; `reset` looks for one again. */
  claude_choose: [{reset: boolean}, ClaudeAccount];
  open_provider_page: [{page:'anthropic_console' | 'chatgpt_usage' | 'claude_code_install' | 'codex_device' | BillingPage}, null];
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
  /** Attaches a map like a modpack folder: a world folder, or with `zip` the zip it is shared as. */
  choose_map: [{ zip: boolean }, string | null];
  /** Asks for a folder and saves the job's translated map in it under a name of its own. */
  export_map: [JobArg & { zip: boolean }, MapCopy | null];
  save_settings: [{ settings: Settings }, Settings];
  set_provider_key: [{ provider: string; key: string }, null];
  /** `key`: absent keeps the saved one, empty removes it. An empty `url` forgets the server. */
  set_custom_server: [{ url: string; key?: string | null }, Settings];
  model_catalog: [{ provider: string; query: string }, Model[]];
  model_facts: [{ids:string[]}, Model[]];
  model_connections: [Empty, Connections];
  /** `roles` limits what the preset may change; `kept` are roles nothing connected could fill. */
  apply_model_preset: [{ preset: PresetChoice; roles: ModelRole[] | null }, { settings: Settings; kept: ModelRole[] }];
  save_model_preset: [{ name: string }, Settings];
  delete_model_preset: [{ name: string }, Settings];
  start_job: [LanguagePair & { allowUpload: boolean; slow?: boolean; scope?: Scope }, RunResult, JobEvent | PublicationEvent];
  resume_job: [JobArg & { allowUpload: boolean }, RunResult, JobEvent | PublicationEvent];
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
  /** The whole queue under one approval. `rows: null`: every failed or warning row nobody has looked at. */
  review_ai: [JobArg & { rows: RowId[] | null }, AiReviewEnd, AiReviewEvent];
  /** What reviews found and kept, for the rows still as they were read. */
  review_ai_saved: [JobArg, AiReview | null];
  /** Drops the suggestions for `rows`, which still count as read; answers with the ones left. */
  review_ai_dismiss: [JobArg & { rows: RowId[] }, AiReview | null];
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
  /** moru.gg's contested groups for these question terms; empty when it can't be asked. */
  term_candidates: [JobArg & { terms: string[] }, TermCandidates[]];
  send_term_proposals: [Empty, ProposalUpdate[]];
  save_job_log: [JobArg, boolean];
  publish_job: [JobArg, Publication];
  await_mod_share: [JobArg, Publication | null];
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
  /** null: this build never updates itself. */
  update_watch: [Empty, UpdateView | null, UpdateView];
  /** Restarts into the new version; while work runs it returns what it waits for. */
  update_install: [Empty, UpdateView];
  /** The attached pack's numbers with `scope` left out of it. */
  scope_preview: [LanguagePair & { scope: Scope }, ScopePreview];
  /** The pack of a job that is not running, by mod and kind. */
  job_scope: [JobArg, JobScope];
  /** For the job's next run: a finished job waits for it, paused. */
  set_job_scope: [JobArg & { scope: Scope }, Job];
  /** `on: null` follows the settings. */
  set_auto_resume: [JobArg & { on: boolean | null }, Job];
  /** Answers once another window watches instead. */
  watch_auto_resume: [Empty, null, AutoEvent];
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
    if (command === 'set_provider_key' || (command === 'set_custom_server' && 'key' in args && args.key)) {
      return Promise.reject(new Error('Key storage requires the installed app.'));
    }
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

/** What went wrong as the app sent it, with the account's cause a `Notice` puts in words. */
export function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  return JSON.stringify(error) ?? String(error);
}

// The app writes `signin-<cause>: <words>`; a paused job keeps the code alone.
const accountCode = new RegExp(`\\bsignin-(${signInCauses.join('|')})(?:: |$)`);

/** What went wrong in the app's own words; an account's cause is `signInCause`'s to tell. */
export function errorDetail(error: unknown): string {
  return errorText(error).replace(accountCode, '');
}

/** Why a sign-in, or a call that needed its account, failed; null when `error` names no cause. */
export function signInCause(error: unknown): SignInCause | null {
  const code = accountCode.exec(errorText(error))?.[1] as SignInCause | undefined;
  return code && code !== 'failed' ? code : null;
}

/** Whether a key was refused because it is a Claude sign-in's token. */
export function isClaudeToken(error: unknown): boolean {
  return errorText(error).startsWith('claude-token: ');
}

export function basename(path: string): string {
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).at(-1) || path;
}

/** Keep filesystem identities intact; remove Windows' extended prefix only for display. */
export function shownPath(path: string): string {
  if (!path.startsWith('\\\\?\\')) return path;
  const plain = path.slice(4);
  return plain.slice(0, 4).toUpperCase() === 'UNC\\' ? `\\\\${plain.slice(4)}` : plain;
}

export function rowKey(id: RowId): string {
  return JSON.stringify([id.file, id.key, id.source_digest]);
}
