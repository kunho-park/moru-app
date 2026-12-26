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
  /** Model that reads pictures; empty follows the chosen preset. */
  pictures_model?: string;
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
  /** The AI new translations use, when no model is named; `use_ai` changes it. */
  ai: string;
  preset: Preset;
  /** How much reviewers read, when it is not the preset's own. */
  review: ReviewDepth | null;
  /** A finished translation goes into the game it came from. */
  auto_apply: boolean;
  theme: 'dark' | 'light' | 'system' | null;
  /** The language packs are translated into; empty follows the window's. */
  target: string;
  /** Tell a person who looks elsewhere that a job is done or needs them. */
  notify: boolean;
  /** What is shown once and was. */
  seen?: SeenOnce[];
};
export type SeenOnce = 'intro' | 'first_setup' | 'older_jobs';
/** What the person changed and nothing else. */
export type SettingsPatch = Partial<Omit<Settings, 'translation'>> & { translation?: Partial<TranslationDefaults> };
export type Account = { name: string };
export type LauncherId = 'curseforge' | 'modrinth' | 'prism' | 'multimc';
export type LauncherRoot = { launcher: LauncherId; path: string | null; custom: boolean; problem?: string | null };
/** `name` is the launcher's own name for the pack, else its folder name. */
export type LauncherInstance = { id: string; launcher: LauncherId; name: string; path: string; played_ms?: number | null } & Omit<InstanceMetadata, 'name'>;
export type LauncherList = { roots: LauncherRoot[]; instances: LauncherInstance[] };
export type InstanceMetadata = {name:string|null; version:string|null; minecraft_version:string|null; loader:string|null; icon:string|null;
  /** A Minecraft map, not a modpack. */
  map?: boolean;
  /** It came in one file: no game runs in it, and `missing_mods` of its mods are only named there. */
  zip?: {missing_mods: number}};
/** What is dragged over the window. A token has what was let go opened: the page never learns what it was. */
export type DropEvent = { event: 'over' } | { event: 'left' } | { event: 'dropped'; token: string };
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
  /** Its translation is in its instance: deleted only after undo. */
  applied: boolean;
  /** Terms offered to moru.gg's shared glossary; absent before the backend knew them. */
  term_proposals?: TermProposals | null;
  /** What it leaves out; null in jobs from before there was a choice. */
  scope?: Scope | null;
  left_out?: LeftOut;
  now: JobNow;
  /** Whether it goes on by itself after a limit. */
  goes_on: boolean;
  /** Who does what, `provider/model` each. */
  crew: JobCrew;
  /** What its own scan would have asked for, when that is more than the cap it holds to. */
  over_usd: number | null;
  quality: Quality | null;
  /** What follows a finished translation; null before it is finished. */
  after: After | null;
  /** The published translation it took instead of making one. */
  taken: { pack_id: string; url: string } | null;
  /** It goes into its game by itself. */
  apply: boolean;
  /** It was finished, and its reviewers read all of it once more. */
  again?: boolean;
  /** What it took of a plan's limits, in percent, where its provider says: the person's own use counts too. */
  plan_use?: PlanUse[];
  /** Pictures that stay as they are because no model could read them. */
  pictures_unread?: number;
  created_ms: number;
  updated_ms: number;
};
export type ReviewDepth = 'off' | 'flagged' | 'full';
export type JobCrew = { translate: string; terms: string; review: string; merge: string; pictures?: string; depth: ReviewDepth };
/** Where a job stands. `sure`: the provider named the time. */
export type JobNow =
  | { state: 'queued' | 'running' | 'done' | 'stopped' }
  | { state: 'waiting'; why: 'limit' | 'network' | 'retry'; at_ms: number; sure: boolean; error: string | null }
  | { state: 'paused'; why: Pause['reason'] | null }
  | { state: 'needs'; what: JobNeed; error: string | null };
/** `unread`: rows the cap or a silent reviewer kept from being read. `kept_source`: rows left untranslated. */
export type Quality = {
  rows: number; read: number; unread: number; corrected: Partial<Record<FindingCategory, number>>; redone: number;
  names: number; kept_source: number;
};
export type FindingCategory = 'format' | 'terminology' | 'style' | 'translation';
export type FinishStep = 'files' | 'place' | 'share';
export type StepView = {
  state: 'off' | 'waiting' | 'doing' | 'done' | 'failed';
  hold: 'game' | 'game_unsure' | 'folder' | 'network' | 'site' | 'name' | null;
  at_ms: number | null; error: string | null;
};
/** How a map is translated: a resource pack alone, or a translated copy of the map. */
export type MapWay = 'pack' | 'copy';
export type MapWayOption = {
  way: MapWay;
  lines: number;
  stays: Record<string, number>;
  blocked: 'pack-empty' | null;
};
/** `behind`: lines changed since the copy was made. `pictures`: pictures with their words translated. */
export type After = Record<FinishStep, StepView> & {
  copy: { directory: string; path: string; zip: boolean; way?: MapWay; behind?: boolean } | null;
  pictures?: number;
  /** Rows of a map that a resource pack alone covers, when the map has any. */
  pack_rows?: number;
};
/** What a button that starts a run says about it. `cap_usd` holds for everything the job spends, `spent_usd` of it is
 * spent. `asks_first`: more than a chat message may start unseen. */
export type Quote = {
  lines: number; pays: 'nothing' | 'plan' | 'money'; expected_usd: number | null; cap_usd: number | null;
  spent_usd: number; unpriced: string | null; minutes: [number, number] | null; asks_first: boolean;
  /** Of `lines`, those the translation memory has: they cost nothing. */
  remembered?: number;
  /** One of its models sees. Without one the pictures stay as they are. */
  sees?: boolean;
};
export type JobOffer = JobCrew & { preset: Preset; quote: Quote; slow: Quote | null; better_reader?: string | null };
/** The choices a run starts with and the price its button showed; one left out is the person's usual. */
export type Order = {
  /** The translation of a map on moru.gg whose lines a new job keeps. */
  keep?: string;
  preset?: Preset; review?: ReviewDepth; apply?: boolean; share?: boolean; slow?: boolean; scope?: Scope;
  /** The provider that takes a job over that goes on. */
  ai?: string;
  capUsd?: number | null; unpriced?: boolean;
};
export type SeenPrice = { capUsd: number | null; unpriced: boolean };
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
  /** Jobs go on with the window closed. */
  runs_without_window: boolean;
  /** `watch_drops` tells what is dropped on the window. */
  takes_drops?: boolean;
};
export type LanguagePair = { source: string; target: string };
/** Where a kept line came from: a finished job, moru.gg, or an older version's folder. */
export type PreviousPreview = {
  reused: number; translate: number;
  sources: { kind: 'job' | 'site' | 'folder'; version?: string | null; rows: number }[];
};
export type Scan = LanguagePair & {
  /** What translating it comes to with each preset; none without an AI. */
  offers: JobOffer[];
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
  /** Ways a map can be translated (pack only vs. map copy); empty for a modpack. */
  ways?: MapWayOption[];
  /** Pictures that may have words (wall pictures on a map, menus and guides in a modpack). */
  pictures?: number;
};
/** Why a text of a map is never translated. */
export type MapReason = 'command' | 'unread_command' | 'stored' | 'texture' | 'unread_chunks' | 'game' | 'argument' | 'disabled' | 'score' | 'drawn';
/** `count`: how often it stands in the map. `place`: one of them, `<review file>#<key>`. */
export type MapLeft = { text: string; reason: MapReason; count: number; place: string };
/** A resource pack attached to a map: bundled inside it or chosen separately by the person. */
export type MapResourcePack = { name: string; chosen: boolean; fits: boolean };
export type MapInfo = {
  name: string; release: string | null; regions: number; chunks: number;
  /** Places with text by what holds it: `signs`, `book_pages`, `functions`… */
  sources: Record<string, number>;
  /** Rows a resource pack alone translates; the others need a copy of the map. */
  pack_rows?: number;
  /** `compressions`: chunks by a compression only a mod or a server knows. */
  unreadable: { compressions: Record<string, number>; damaged_chunks: number; files: string[] };
  /** Names and texts that stay whatever is translated. */
  left: MapLeft[];
  /** The resource pack used with this map (bundled or chosen separately); null when none. */
  pack?: MapResourcePack | null;
};
/** A translated copy of a map. `directory`: the folder that opens — the copy, or the one its zip is in.
 * `withheld`: rows to fix in review; `left`: texts the map keeps whatever is translated. */
export type MapCopy = {
  directory: string; path: string; zip: boolean; translated: number; pictures?: number; withheld: Withheld; left: MapLeft[]; open_error: string | null;
};
/** The lines of a map that a resource pack alone translates, as one: `translated` of `of`. `withheld`: those of them to fix in review. */
export type MapPack = {
  directory: string; path: string; translated: number; of: number; withheld: Withheld; open_error: string | null;
};
/** One picture of a job (map wall or modpack menu/guide), before and after drawing its translated lines.
 * `coarse: false` for soft-edge pictures (shown smooth instead of pixelated). `about` is English and for models. */
export type MapPicture = {
  width: number; height: number; about: string; before: string; after: string | null; left: [string, string][]; coarse?: boolean;
};
/** An unsaved review draft sent to `map_look`. */
export type LookDraft = { file: string; key: string; text: string };
/** A runtime value substituted by the game while playing; `text` is only a stand-in. */
export type LookValue = {
  kind: 'score' | 'selector' | 'nbt' | 'key' | 'argument' | 'translation' | 'object';
  name: string;
};
export type LookSpan = {
  text: string; color: string;
  bold?: true; italic?: true; underlined?: true; strikethrough?: true; obfuscated?: true;
  font?: string;
  x: number | null; width: number | null;
  row?: number;
  value?: LookValue;
};
export type LookLine = { spans: LookSpan[]; width: number | null; cut?: LookSpan[] };
export type LookDialogButton = { width: number; label: LookLine; tooltip?: LookLine[] };
export type Look =
  | {
    kind: 'sign'; wood: string | null; hanging: boolean; wall: boolean; back: boolean;
    dye: string; glowing: boolean; outline?: string; width: number; line_height: number; lines: LookLine[];
  }
  | {
    kind: 'book'; signed: boolean; title?: LookLine; author?: LookLine; generation: number;
    page: number | null; pages: number; width: number; line_height: number; lines: LookLine[]; over?: LookLine[];
  }
  | { kind: 'item'; id: string | null; name: LookLine | null; lore: LookLine[]; line_height: number }
  | {
    kind: 'display'; width: number; line_height: number; align: 'left' | 'center' | 'right';
    background: string | null; opacity: number; shadow: boolean; see_through: boolean; lines: LookLine[];
  }
  | { kind: 'name'; of: 'entity' | 'container' | 'map'; id: string | null; line: LookLine }
  | { kind: 'chat'; width: number; line_height: number; lines: LookLine[] }
  | { kind: 'title'; title: LookLine | null; subtitle: LookLine | null }
  | { kind: 'action_bar'; line: LookLine }
  | { kind: 'boss_bar'; line: LookLine; color: string; overlay: string }
  | { kind: 'sidebar'; title: LookLine | null; entries: { name: LookLine; score: LookLine | null }[]; width: number | null; line_height: number }
  | {
    kind: 'dialog'; title: LookLine | null;
    body: { item?: string; width: number; lines: LookLine[] }[];
    inputs: { of: 'text' | 'boolean' | 'single_option' | 'number_range'; width: number; label: LookLine | null; options?: LookLine[] }[];
    buttons: LookDialogButton[]; columns: number; exit?: LookDialogButton;
  }
  | { kind: 'advancement'; frame: 'task' | 'goal' | 'challenge'; icon: string | null; title: LookLine[]; description: LookLine[]; width: number; description_width: number }
  | { kind: 'tooltip'; width: number; line_height: number; lines: LookLine[] }
  | { kind: 'text'; lines: LookLine[] };
export type PlaceLook = {
  dimension?: string; at?: [number, number, number]; file?: string; line?: number;
  rows: { file: string; key: string }[];
  before: Look;
  after: Look | null;
  refused?: { row: number; why: string }[];
};
export type MapLook = { places: PlaceLook[]; count: number };
export type Model = { id: string; name: string; context_tokens?:number|null; input_usd_per_m?:number|null; output_usd_per_m?:number|null; tool_calls?:boolean|null; sees?:boolean|null; efforts?:readonly ModelEffort[]; recommended?:readonly ModelUse[] };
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
  blocked: 'not_completed' | 'example' | 'map' | 'zip' | 'no_instance' | 'moved' | null;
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
export type JobEvent =
  | { event: 'job'; job: Job; control_id: string }
  /** What everyone on the job goes by: written just now, or by an earlier run. */
  | ({ event: 'brief' } & Brief)
  /** What a thing is called from here on. `before`: its name so far, if that was another; `why` in the target language. */
  | { event: 'named'; source: string; target: string; before: string | null; why: string | null; rows: number }
  | Preparing
  | { event: 'plan'; total: number; settled: number }
  | { event: 'progress'; file: string; done: number; total: number }
  | { event: 'batch_started'; request_id: number; file: string; key: string; entries: number;
      stage: 'pictures' | 'translate' | 'missing' | 'refine' | 'unchanged' | 'rules' | 'brief' | 'terms' | 'review' | 'merge' | 'redo';
      samples: {key: string; source: string}[] }
  /** Rows, pictures, or scenes for the review. */
  | { event: 'stage'; stage: 'pictures' | 'brief' | 'terms' | 'translate' | 'review' | 'redo'; done: number; total: number }
  | { event: 'corrected'; file: string; key: string; source: string; before: string | null; after: string;
      category: FindingCategory; reason: string | null }
  | { event: 'batch_finished'; request_id: number; status: 'success' | 'partial' | 'error' | 'cancelled';
      reason: 'validation' | 'quota' | 'credit' | 'account_refused' | 'budget' | 'transport' | 'output' | null; samples: {key: string; translated: string | null; errors: string[]}[] }
  | { event: 'entry_done'; file: string; key: string; source: string; translated: string }
  | { event: 'entry_failed'; file: string; key: string; errors: string[] }
  | { event: 'usage'; usage: Usage }
  | { event: 'paused'; pause: Pause }
  | { event: 'term_message'; message: TermMessage }
  /** A model chain moved to its next model for the rest of the run. */
  | { event: 'model_switched'; role: 'translate' | 'terms' | 'review' | 'review_merge'; from: string; to: string; cause: 'quota' | 'auth' | 'model_gone' | 'capacity' }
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
  /** A person settled it. */
  reviewed: boolean;
  changed: boolean;
  /** The job's reviewers changed it, and no person did since. */
  corrected?: { before: string | null; category: FindingCategory; reason: string | null; model: string };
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
export type ReviewBatch = { id: number; rows: number; undone: boolean; by?: 'person' | 'ai' };

export type ReviewTerm = {source:string; target:string; key_scope:string[]};
/** What a file's text is for. */
export type TextKind = 'language' | 'quests' | 'books' | 'scripts' | 'menus' | 'data' | 'world' | 'pictures';
/** What a job leaves out: mods by declared id, kinds of text, and scan paths, where one ending in `/` is everything
 * below it. Everything else in the pack is translated, also what an update adds. `way: 'pack'` translates only what
 * a resource pack alone can change on a map; absent changes a copy of the map. */
export type Scope = { mods?: string[]; kinds?: TextKind[]; files?: string[]; way?: 'pack' };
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
export type ScopePreview = Pick<Scan, 'files' | 'entries' | 'existing' | 'pending' | 'offers'> & {
  scope: Scope; left_out: LeftOut; previous: PreviousPreview | null; ways?: MapWayOption[];
};
/** `pending`: lines a resumed run would send with this choice. */
export type JobScope = { scope: Scope; units: ScopeUnit[]; left_out: LeftOut; pending: number; ways?: MapWayOption[] };
/** What the window hears about jobs, whoever started them. */
export type JobsEvent =
  | { event: 'run'; id: string; message: JobEvent }
  | { event: 'done'; id: string; result: RunResult }
  | { event: 'failed'; job: Job; error: string }
  | { event: 'job'; job: Job }
  /** A file of the translation is where it is used: in the game, or in a map's copy. */
  | { event: 'placed'; id: string; file: string }
  /** The person asked for it from outside the window. */
  | { event: 'open'; id: string };
export type Storage = { folder: string; bytes: number; cache_bytes: number };

/** The recipe a translation follows, by the fast and the strong model of the person's AI: the fast one does it all and
 * reviewers read what checks flagged; the strong one settles names and reviews every line; or it does it all. */
export type Preset = 'quick' | 'balanced' | 'best';
/** An AI that can translate, as this computer has it. `kind`: who pays; `account`: who is signed in, or the
 * organization that is billed. `models`: what presets use, when it is `ready` (`pictures`: best picture reader, or null). */
export type AiConnection = {
  provider: string;
  kind: 'plan' | 'key' | 'local';
  state: 'ready' | 'signed_out' | 'expired' | 'not_installed' | 'too_old' | 'needs_consent' | 'offline' | 'failed';
  account: string | null;
  detail: string | null;
  models: { fast: string; strong: string; pictures?: string | null } | null;
};
/** A map's translation on moru.gg. `exact`: made from the very same text. `lines` of the map's `of` lines fit. */
export type SharedMap = {
  id: string; name: string; version: string | null; url: string; exact: boolean; lines: number; of: number; author: string | null; downloads: number;
  way?: MapWay | null;
};
export type PlanUse = { provider: string; session: number | null; week: number | null };
/** What everyone who worked on a job was told about its pack. `about`, `who`, `how` and `rules` are English, for the models;
 * `told`, `name` and `tone` say it to the person, in the target language, where the run wrote them. */
export type Brief = { about: string; told?: string; voices: { who: string; name?: string; how: string; tone?: string }[]; rules: string[] };
export type JobFacts = { brief: Brief | null; names: { source: string; target: string }[]; decided: number };
/** A finished line worth showing, as a player reads it: without its codes. */
export type Sample = { kind: TextKind; file: string; key: string; source: string; text: string; corrected: boolean };
/** One place a map shows a row (`row` is its place in the scene): what holds it, and where. */
export type Shown = {
  row: number; holder: string; dimension?: string; at?: [number, number, number]; back?: boolean; file?: string; line?: number;
  block?: { dimension: string; at: [number, number, number] }; to?: string;
};
export type MapScene = { id: string; kind: string; rows: { file: string; key: string }[]; shown?: Shown[] };
/** `files`: in the order they were asked for. */
export type ReviewPlaces = { files: { name: string | null; kind: TextKind }[]; scenes: MapScene[] };
/** An AI that can go on with a job, and what is left at its price. */
export type JobAi = AiConnection & { crew: JobCrew; quote: Quote };
/** What a job waits for that only the person can put right: a price nobody showed them, the cap that was reached, the
 * AI's credit or sign-in, a model that is gone, the pack's folder, another version of the pack, nothing left to
 * translate, a refused batch, a full disk, or a run that failed again and again. */
export type JobNeed = 'approval' | 'budget' | 'credit' | 'sign_in' | 'model' | 'folder' | 'map_pack' | 'version' | 'nothing' | 'batch' | 'disk' | 'trouble';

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
  claude_login: [{attemptId: string}, ClaudeAccount, ClaudeStep?];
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
  /** The language the open pack is written in; null where its files do not say. */
  pack_language: [Empty, string | null];
  scan_selected: [LanguagePair, Scan, { done: number; total: number | null; found: Partial<Record<TextKind, number>> }?];
  cancel_scan: [Empty, null];
  /** Attaches a map like a modpack folder: a world folder, or with `zip` the zip it is shared as. */
  choose_map: [{ zip: boolean }, string | null];
  /** Attaches a separate resource pack (ZIP or folder) to the currently selected map. */
  choose_map_pack: [{ zip: boolean }, MapResourcePack | null];
  /** Attaches a dropped resource pack (`pack.mcmeta`) to the currently selected map; returns null without consuming the token if it is not a resource pack. */
  choose_dropped_map_pack: [{ token: string }, MapResourcePack | null];
  /** Takes the separately chosen resource pack off the currently selected map. */
  clear_map_pack: [Empty, null];
  open_dropped: [{ token: string }, string];
  /** Asks for a folder and saves the job's translated map in it under a name of its own. */
  export_map: [JobArg & { zip: boolean }, MapCopy | null];
  /** Asks for a folder and saves only the resource pack covering a map's language-key rows. */
  export_map_pack: [JobArg, MapPack | null];
  /** One picture of a job (map wall or modpack texture), original and with the review's current lines drawn in. */
  picture: [JobArg & { picture: string }, MapPicture];
  /** How a map row looks in the game (sign, book, tooltip, display, chat…), before and with drafts. */
  map_look: [JobArg & { file: string; key: string; texts: LookDraft[] }, MapLook];
  patch_settings: [{ patch: SettingsPatch }, Settings];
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
  /** Starting is the approval: the run goes on by itself and speaks through `watch_jobs`. */
  start_job: [LanguagePair & { order: Order }, Job];
  resume_job: [JobArg & { order: Order }, Job];
  /** Read a finished translation over again. */
  review_job: [JobArg & { order: Order }, Job];
  job_quote: [JobArg & { scope: Scope | null; review: boolean }, Quote];
  /** The mod each of `files` is of and what its text is for, and a map's scenes. */
  review_places: [JobArg & { files: string[] }, ReviewPlaces];
  job_facts: [JobArg, JobFacts];
  job_samples: [JobArg, Sample[]];
  /** Who else here can go on with a job that stopped. */
  job_ais: [JobArg, JobAi[]];
  /** `gameClosed`: the person's own word. */
  take_step: [JobArg & { step: FinishStep; gameClosed: boolean }, Job];
  relocate_job: [JobArg, Job | null];
  /** The best translation moru.gg has for the chosen map. */
  shared_map: [LanguagePair, SharedMap | null];
  take_map: [LanguagePair & { id: string; url: string }, Job];
  /** Answers once another window watches instead. */
  watch_jobs: [Empty, null, JobsEvent];
  watch_drops: [Empty, null, DropEvent];
  ai_connections: [Empty, AiConnection[]];
  use_ai: [{ provider: string }, Settings];
  play_options: [JobArg, 'start' | 'open' | null];
  play: [JobArg, null];
  shared_packs: [{ target: string }, null, { id: string; shared: ExistingTranslation | null }];
  take_existing: [LanguagePair & { packId: string }, Job, { step: 'download' | 'applying' }];
  storage: [Empty, Storage];
  clear_cache: [Empty, Storage];
  open_data_folder: [Empty, null];
  open_logs: [Empty, null];
  pause_job: [JobArg, null];
  cancel_job: [JobArg, null];
  /** `id` is the run's control id, like `pause_job`'s. */
  set_job_concurrency: [JobArg & { limit: number }, null];
  review_rows: [JobArg & { filter: ReviewFilter }, ReviewRow[]];
  review_replace: [JobArg & { filter: ReviewFilter; find: string; replacement: string; rows: RowId[] | null }, ReviewPreview];
  review_edit: [JobArg & { edits: { id: RowId; text: string }[] }, ReviewPreview];
  retranslate_quote: [JobArg & { rows: RowId[] }, Quote];
  review_retranslate: [JobArg & { rows: RowId[]; price: SeenPrice }, ReviewPreview, RetranslateEvent?];
  review_commit: [JobArg & { preview: ReviewPreview; rows: RowId[] }, ReviewBatch];
  review_batches: [JobArg, ReviewBatch[]];
  review_undo: [JobArg & { batch: number }, ReviewBatch];
  review_terms: [JobArg & {query:string}, ReviewTerm[]];
  review_term_replace: [JobArg & {term:ReviewTerm;find:string;rows:RowId[]|null}, ReviewPreview];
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
  previous_translation: [{ folder: string; source: string; target: string }, ScopePreview | null];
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
  scope_preview: [LanguagePair & { scope: Scope; shared?: string | null }, ScopePreview];
  /** The pack of a job that is not running, by mod and kind. */
  job_scope: [JobArg, JobScope];
  /** For the job's next run; a finished job stays finished, and rejects what needs a run of its own. */
  set_job_scope: [JobArg & { scope: Scope }, Job];
  /** `on: null` follows the settings. */
  set_auto_resume: [JobArg & { on: boolean | null }, Job];
};

type Cmd = keyof Commands;
type EventFor<C extends Cmd> = Commands[C]['length'] extends 2 ? never
  : Commands[C] extends [unknown, unknown, (infer Message)?] ? Message : never;
/** The app turns down a call without the listener its command has, unless the command's event is optional (`Event?`). */
type Listener<C extends Cmd> = Commands[C]['length'] extends 2 ? []
  : Commands[C] extends [unknown, unknown, unknown] ? [onEvent: (event: EventFor<C>) => void]
    : [onEvent?: (event: EventFor<C>) => void];
export interface DesktopClient {
  readonly kind: 'native' | 'bridge' | 'offline';
  call<C extends Cmd>(command: C, args: Commands[C][0], ...listener: Listener<C>): Promise<Commands[C][1]>;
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
        socket.send(JSON.stringify({ command, args, listens: callback !== undefined }));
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
