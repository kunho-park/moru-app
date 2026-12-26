import { tick, untrack } from 'svelte';
import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { actions, resolveCommand, type Command } from './commands';
import { copy, gameLocales, locales, type Key } from './copy';
import { ExistingLookup } from './existing.svelte';
import { InstanceApplies } from './instanceApply';
import {
  basename, errorDetail, errorText,
  type Account, type ChatCall, type DesktopClient, type Job, type JobDeletion, type JobRefusal, type JobsEvent, type LanguagePair, type LauncherId, type LauncherList, type ExportResult, type InstanceMetadata,
  type Locale, type MapCopy, type MapPack, type Order, type PreviousPreview, type Quote, type Scan, type Settings, type SettingsPatch, type ExportOptions,
  type JobScope, type Scope, type SeenOnce, type Withheld,
} from './ipc';
import { mapCause } from './mapCopy';
import { JobRun } from './run.svelte';
import { billingPage } from './providers';
import { deliveryProblem } from './publication';
import { INTRO_SEEN_KEY } from '../launch/store';
import { ReviewDesk } from './ReviewDesk.svelte';
import { isReviewRequest } from './reviewCopy';
import { matchingPacks, packIntent, type PackIntent } from './packIntent';
import { readTheme } from './theme.svelte';
import type { ToolGroup } from './toolboxCopy';
import { chatState, runTool, stopReply, ToolCard, Turn, type TurnStop } from './chatTools.svelte';

export type Surface = 'lanes' | 'review' | 'log';
export type WindowName = 'settings' | 'models' | 'account' | 'export' | 'publish' | 'folder' | 'pause' | 'cancel' | 'map' | 'toolbox';
export type SettingsPage = 'account' | 'models' | 'translation' | 'settings' | 'export' | 'glossary' | 'shortcuts';
/** `page` picks a settings page; `tools` a toolbox group; `export` the export window's options. */
export type DialogRequest = { kind: WindowName; id: string | null; text?: string; run?: JobRun; page?: SettingsPage; tools?: ToolGroup; export?: ExportOptions };
/** `cause`: a localized reason that replaces the generic title; `detail` stays the raw text. */
export type Notice = { title: Key; cause?: string; detail?: string };
/** Native commands that hold a job's lease; one at a time per job. */
const leased: Record<string, true> = {
  review_rows: true, review_replace: true, review_edit: true, review_retranslate: true, review_commit: true,
  review_batches: true, review_undo: true, review_terms: true, review_term_replace: true, retranslate_quote: true,
  picture: true, map_look: true,
};
function jobArg(args: unknown): string | null {
  const id = (args as { id?: unknown } | null)?.id;
  return typeof id === 'string' ? id : null;
}
/** Windows about one job, which close when it is deleted. */
const jobWindows: Partial<Record<WindowName, true>> = { export: true, publish: true, pause: true, cancel: true };
const refusalCopy: Record<Exclude<JobRefusal['reason'], 'missing'>, Key> = {
  running: 'refusedRunning', busy: 'refusedBusy', applied: 'refusedApplied', invalid: 'refusedInvalid', failed: 'refusedFailed',
};

/** A translate request keeps the pack it was answered with, so a later pick never rewrites history.
 * `pack: null`: sent to the chat model with no pack, and never bound to a later pick.
 * `stopped`: where a chat message ended because the person moved on. */
type Entry = { id: number; at: number } & (
  { kind: 'user' | 'assistant'; text: string; pack?: { path: string; name: string } | null } | { kind: 'tool'; card: ToolCard }
  | { kind: 'stopped'; cause: TurnStop }
);
/** One conversation: a new translation's, or a job's. */
export class Thread {
  session: string | null = null;
  inFlight = $state(false);
  /** The chat model's question waiting for the person: typed text answers it. */
  asking = $state.raw<ToolCard | null>(null);
  entries = $state<Entry[]>([]);
  #next = 0;

  text(kind: 'user' | 'assistant', text: string, pack?: { path: string; name: string } | null): number {
    this.entries.push({ id: ++this.#next, at: Date.now(), kind, text, pack });
    return this.#next;
  }
  drop(id: number): void {
    this.entries = this.entries.filter(entry => entry.id !== id);
  }
  append(text: string): void {
    const last = this.entries.at(-1);
    if (last?.kind === 'assistant') last.text += text;
    else this.text('assistant', text);
  }
  tool(card: ToolCard): void {
    this.entries.push({ id: ++this.#next, at: Date.now(), kind: 'tool', card });
  }
  ended(cause: TurnStop): void {
    this.entries.push({ id: ++this.#next, at: Date.now(), kind: 'stopped', cause });
  }
}

export function readPreference(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}
export function writePreference(key: string, value: string): void {
  try { localStorage.setItem(key, value); } catch { /* UI preferences are optional. */ }
}
const localeKey = 'moru:display-language';
const seenKeys: Record<SeenOnce, string> = {
  intro: INTRO_SEEN_KEY, first_setup: 'moru:first-setup-dismissed', older_jobs: 'moru:older-jobs-seen',
};
const normalizeLocale = (value: string) => value.trim().toLowerCase().replaceAll('-', '_');
/** The game's own code for the language the window speaks. */
const windowLanguage: Record<Locale, string> = { ko: 'ko_kr', en: 'en_us', ja: 'ja_jp', 'zh-CN': 'zh_cn' };
/** Review fixes go this long after the last one: moru.gg takes 5 batches an hour. */
const proposalDelay = 3 * 60_000;

export class WorkbenchState {
  readonly client: DesktopClient;
  connection = $state<'loading' | 'connected' | 'offline' | 'error'>('loading');
  bootProblem = $state<string | null>(null);
  notice = $state.raw<Notice | null>(null);
  locale = $state<Locale>('ko');
  text = $derived(copy(this.locale));
  #number = $derived(new Intl.NumberFormat(this.locale));
  #languageNames = $derived(new Intl.DisplayNames(this.locale, {type:'language', fallback:'none'}));
  #money = $derived(new Intl.NumberFormat(this.locale, { style: 'currency', currency: 'USD', maximumFractionDigits: 4 }));
  #date = $derived(new Intl.DateTimeFormat(this.locale, { dateStyle: 'medium', timeStyle: 'short' }));
  #clock = $derived(new Intl.DateTimeFormat(this.locale, { hour: '2-digit', minute: '2-digit', second: '2-digit' }));
  #duration = $derived((['hour', 'minute', 'second'] as const).map(unit =>
    new Intl.NumberFormat(this.locale, {style:'unit', unit, unitDisplay:'short', maximumFractionDigits:2})));
  version = $state('');
  previewBuild = $state(false);
  webOrigin = $state<string | null>(null);
  settings = $state.raw<Settings | null>(null);
  account = $state.raw<Account | null>(null);
  signingIn = $state(false);
  signingOut = $state(false);
  #lastWebCancel: Promise<void> = Promise.resolve();
  #settingsWrite: Promise<void> = Promise.resolve();
  #pendingWrites = $state(0);
  get savingSettings(): boolean { return this.#pendingWrites !== 0; }
  #webWait: { id: string; cancel: () => void } | null = null;
  jobs = $state.raw<Job[]>([]);
  jobId = $state<string | null>(null);
  job = $derived(this.jobs.find((job) => job.id === this.jobId) ?? null);
  folder = $state<string | null>(null);
  selectedInstance = $state.raw<InstanceMetadata | null>(null);
  launchers = $state.raw<LauncherList | null>(null);
  launcherBusy = $state(false);
  launcherError = $state<string | null>(null);
  #launcherLoad: Promise<void> | null = null;
  folderName = $derived(this.selectedInstance?.name ?? this.launchers?.instances.find(pack => pack.path === this.folder)?.name ?? (this.folder ? basename(this.folder) : ''));
  example = $state(false);
  source = $state('en_us');
  target = $state('ko_kr');
  pair = $derived({ source: normalizeLocale(this.source), target: normalizeLocale(this.target) });
  validPair = $derived(/^[a-z0-9_]+$/.test(this.pair.source) && /^[a-z0-9_]+$/.test(this.pair.target) && this.pair.source !== this.pair.target);
  scan = $state.raw<Scan | null>(null);
  /** Lines an earlier version's translation keeps for the checked pack, keyed like the scan. */
  previous = $state.raw<{ scan: Scan; preview: PreviousPreview } | null>(null);
  checked = $derived(this.scan?.folder === this.folder && this.scan?.source === this.pair.source &&
    this.scan?.target === this.pair.target ? this.scan : null);
  /** Goes up with every finished check: `checked` is a new object whenever the choice of what to leave out changes. */
  checkId = $state(0);
  attaching = $state(false);
  scanning = $state(false);
  // The check in flight, and the pack, pair and models last checked: a draft checks each combination once by itself.
  #check: { key: string; done: Promise<boolean> } | null = null;
  #checkedKey = '';
  #checkKey = $derived([this.folder, this.pair.source, this.pair.target, estimateModels(this.settings)].join('\n'));
  /** The attached pack waits for a check nobody started for its pair and models. */
  get checkDue(): boolean { return Boolean(this.folder) && !this.checked && this.#checkKey !== this.#checkedKey; }
  live = $state<JobRun | null>(null);
  liveId = $state<string | null>(null);
  runs = new SvelteMap<string, JobRun>();
  /** Whoever else follows the jobs hears each event once this state took it in. */
  readonly listeners = new Set<(event: JobsEvent) => void>();
  /** Told of every pack that was checked, and of models that changed what one costs. */
  onChecked: (scan: Scan) => void = () => {};
  onModels: () => void = () => {};
  /** Jobs go on with the window closed. */
  runsWithoutWindow = $state(false);
  takesDrops = $state(false);
  /** Jobs whose mod packs are still uploading, followed until they are done. */
  #modShares = new Set<string>();
  /** A deletion is waiting for its native question or removing folders. */
  deleting = $state(false);
  /** Lease-holding commands queued or running per job. */
  #work = new SvelteMap<string, number>();
  #lanes = new Map<string, Promise<void>>();
  /** Jobs whose automatic export is being rebuilt after review changes. */
  exporting = new SvelteSet<string>();
  #refreshing = new Set<string>();
  #refreshAgain = new Set<string>();
  #refreshTimers = new Map<string, number>();
  /** Cancels the review fixes' pending send. */
  #proposalWait: () => void = () => {};
  readonly #jobClient: DesktopClient;
  run = $derived(this.jobId ? this.runs.get(this.jobId) ?? null : this.liveId ? null : this.live);
  pane = $state<Surface>('lanes');
  /** Below 960 px the panel is a drawer over the conversation, closed each time
   * the window narrows; wider windows keep the remembered choice. */
  #narrow = $state(false);
  #panelClosed = $state(readPreference('moru:inspector') === 'closed');
  #drawerOpen = $state(false);
  get narrow(): boolean { return this.#narrow; }
  get inspectorCollapsed(): boolean { return this.narrow ? !this.#drawerOpen : this.#panelClosed; }
  #reviewId = $derived(this.job && this.liveId !== this.job.id && this.job.state !== 'running' ? this.job.id : null);
  /** Only a settled job has a review desk: a running one never swaps the run view away. */
  reviewDesk = $derived.by(() => { const id = this.#reviewId; return id ? untrack(() => new ReviewDesk(this.#jobClient, id)) : null; });
  /** Failed and warned rows: the loaded review desk, else this run's failures. */
  get reviewIssues(): number | null {
    const counts = this.reviewDesk?.loaded ? this.reviewDesk.counts : null;
    return counts ? counts.failed + counts.warning : (this.run?.result?.stats.failed_entries ?? this.run?.failures) || null;
  }
  #lastExports = new SvelteMap<string, ExportResult>();
  /** What each job's newest export of this session left in the source text. */
  #exportWithheld = new SvelteMap<string, Withheld>();
  /** The copy of a job's map saved last in this session. */
  mapCopies = new SvelteMap<string, MapCopy>();
  /** The resource-pack-only export of a job's map saved last in this session. */
  mapPacks = new SvelteMap<string, MapPack>();
  exportHandoffId = $state<string | null>(null);
  dialog = $state.raw<DialogRequest | null>(null);
  setup = $state(false);
  #draft = $state.raw(new Thread());
  /** The chat message in flight, pinned to what it was about. */
  #turn: Turn | null = null;
  #threads = new SvelteMap<string, Thread>();
  thread = $derived(this.jobId ? this.#threads.get(this.jobId) ?? this.#draft : this.#draft);

  /** What moru.gg already has of the attached pack. */
  readonly existing: ExistingLookup;
  /** 「인스턴스에 바로 적용」 per job. */
  readonly applies: InstanceApplies;

  constructor(client: DesktopClient) {
    this.client = client;
    this.#jobClient = this.#leasedClient(client);
    this.existing = new ExistingLookup(client);
    this.applies = new InstanceApplies(client, (id, task) => this.serial(id, task), (id, applied) => {
      const job = this.jobs.find(item => item.id === id);
      if (job && job.applied !== applied) this.#upsert({ ...job, applied });
    });
    const stored = readPreference(localeKey);
    if (stored && Object.hasOwn(locales, stored)) this.locale = stored as Locale;
    // Tests build the state without a window.
    const narrow = globalThis.matchMedia?.('(max-width: 960px)');
    this.#narrow = narrow?.matches ?? false;
    narrow?.addEventListener('change', event => { this.#narrow = event.matches; this.#drawerOpen = false; });
  }

  /** True while a command holding this job's lease is queued or running;
   * anything else that needs the lease shows busy instead of failing. */
  jobBusy(id: string): boolean { return this.#work.has(id); }

  /** Run lease-holding native work for one job in order, so a second command
   * waits for the first instead of being refused. */
  serial<T>(id: string, task: () => Promise<T>): Promise<T> {
    this.#work.set(id, (this.#work.get(id) ?? 0) + 1);
    const run = (this.#lanes.get(id) ?? Promise.resolve()).then(task);
    const settled = run.then(() => {}, () => {}).then(() => {
      const left = (this.#work.get(id) ?? 1) - 1;
      if (left > 0) this.#work.set(id, left); else this.#work.delete(id);
      if (this.#lanes.get(id) === settled) this.#lanes.delete(id);
    });
    this.#lanes.set(id, settled);
    return run;
  }

  /** The review desk's client: its lease-holding calls take their turn, and a
   * committed change or undo marks the job's publication and export behind. */
  #leasedClient(client: DesktopClient): DesktopClient {
    return {
      kind: client.kind,
      call: (command, args, ...listener) => {
        const id = jobArg(args);
        if (!id || !Object.hasOwn(leased, command)) return client.call(command, args, ...listener);
        const reply = this.serial(id, () => client.call(command, args, ...listener));
        if (command === 'review_commit' || command === 'review_undo') void reply.then(() => this.#reviewed(id), () => {});
        return reply;
      },
    };
  }

  /** Reviewed rows changed: a publication is now behind, and the automatic
   * export is rebuilt once the changes pause. */
  #reviewed(id: string): void {
    const job = this.jobs.find(item => item.id === id);
    const publication = job?.publication;
    if (job && publication?.review_revision != null && !publication.changed) {
      this.#upsert({ ...job, publication: { ...publication, changed: true } });
    }
    this.applies.reviewed(id);
    window.clearTimeout(this.#refreshTimers.get(id));
    this.#refreshTimers.set(id, window.setTimeout(() => {
      this.#refreshTimers.delete(id);
      void this.refreshExport(id);
    }, 1500));
    this.#proposeSoon();
  }

  /** Terms waiting in any job go to moru.gg's shared glossary: at start,
   * after every run and a while after the last review fix. A failure waits
   * for the next of those; each job's line follows what was sent. */
  async sendTermProposals(): Promise<void> {
    this.#proposalWait();
    if (this.client.kind === 'offline' || !this.webOrigin || !this.settings?.propose_terms) return;
    try {
      for (const { id, term_proposals } of await this.client.call('send_term_proposals', {})) {
        const job = this.jobs.find(item => item.id === id);
        if (job) this.#upsert({ ...job, term_proposals });
      }
    } catch {
      // Kept in the job folder for the next try.
    }
  }

  #proposeSoon(): void {
    this.#proposalWait();
    const timer = setTimeout(() => void this.sendTermProposals(), proposalDelay);
    this.#proposalWait = () => clearTimeout(timer);
  }

  /** Rebuild a job's automatic export if review moved past it. A failure
   * keeps the old export; a quiet check on opening a job shows neither
   * progress nor errors. */
  async refreshExport(id: string, quiet = false): Promise<void> {
    // A map's copy is the person's own world from the moment it is saved.
    if (this.jobs.find(job => job.id === id)?.is_map) return;
    if (this.#refreshing.has(id)) {
      // A change may have landed after the running check read the journal.
      if (!quiet) this.#refreshAgain.add(id);
      return;
    }
    this.#refreshing.add(id);
    if (!quiet) this.exporting.add(id);
    try {
      const rebuilt = await this.serial(id, () => this.client.call('refresh_export', { id }));
      if (rebuilt) {
        // The receipt follows the job's own export record from now on.
        this.#lastExports.delete(id);
        this.#keepWithheld(id, rebuilt);
        await this.#reloadJob(id);
      }
    } catch (error) {
      if (!quiet && this.jobId === id) this.notify('error', error, deliveryProblem(this.locale, errorDetail(error)));
    } finally {
      this.#refreshing.delete(id);
      this.exporting.delete(id);
      if (this.#refreshAgain.delete(id)) void this.refreshExport(id);
    }
  }

  #reloadJob(id: string): Promise<void> {
    return this.#reloadJobs(job => job.id === id);
  }

  async #reloadJobs(which: (job: Job) => boolean): Promise<void> {
    const state = await this.client.call('workspace_state', {}).catch(() => null);
    for (const job of state?.jobs ?? []) if (which(job)) this.#upsert(job);
  }

  number(value: number): string { return this.#number.format(value); }
  money(value: number): string { return this.#money.format(value); }
  date(value: number): string { return this.#date.format(value); }
  time(value: number): string { return this.#clock.format(value); }
  /** What a run comes to at the most. */
  quoteText({ pays, unpriced, cap_usd, spent_usd }: Quote): string {
    if (unpriced) return this.text.unpricedApi;
    if (pays === 'nothing') return this.text.localCost;
    if (pays === 'plan') return this.text.planQuota;
    return cap_usd === null ? this.text.noEstimate : `≤ ${this.money(Math.max(0, cap_usd - spent_usd))}`;
  }
  elapsed(seconds: number): string {
    if (!Number.isFinite(seconds) || seconds < 0) return '—';
    if (seconds < 60) return this.#duration[2]!.format(seconds);
    const whole = Math.floor(seconds);
    const units = [Math.floor(whole / 3600), Math.floor(whole / 60) % 60, whole % 60];
    return units.flatMap((n, i) => n ? [this.#duration[i]!.format(n)] : []).join(' ');
  }
  languageName(code: string): string {
    return Object.hasOwn(gameLocales, code) ? this.#languageNames.of(gameLocales[code]!) ?? code : code;
  }
  languagePair(pair: LanguagePair): string { return `${this.languageName(pair.source)} → ${this.languageName(pair.target)}`; }

  async initialize(): Promise<void> {
    if (this.client.kind === 'offline') {
      this.connection = 'offline';
      return;
    }
    this.connection = 'loading';
    this.bootProblem = null;
    try {
      const initial = await this.client.call('workspace_state', {});
      this.jobs = initial.jobs.toSorted((a, b) => b.updated_ms - a.updated_ms);
      for (const job of this.jobs) if (job.publication?.sharing) this.#followModShare(job.id);
      this.version = initial.version;
      this.previewBuild = initial.preview;
      this.webOrigin = initial.web_origin;
      this.runsWithoutWindow = initial.runs_without_window;
      this.takesDrops = initial.takes_drops ?? false;
      this.folder = initial.selected_folder;
      this.selectedInstance = initial.selected_instance;
      this.example = initial.selected_is_example ?? false;
      this.settings = initial.settings;
      this.account = initial.account;
      if (initial.settings.target) this.target = initial.settings.target;
      this.#setLocale(initial.settings.ui_locale);
      this.setup = !initial.settings.translate_model && !initial.settings.ai && !initial.jobs.length && !this.hasSeen('first_setup');
      this.connection = 'connected';
      this.#keepOnFile();
      void this.loadLaunchers();
      void this.sendTermProposals();
      this.#watchJobs();
    } catch (problem) {
      this.bootProblem = errorDetail(problem);
      this.connection = 'error';
    }
  }

  #setLocale(locale: Locale): void {
    this.locale = Object.hasOwn(locales, locale) ? locale : 'ko';
    writePreference(localeKey, this.locale);
    // Until the person picks one, packs are translated into the window's language. A pack that is in it asks for another.
    if (this.settings && !this.settings.target) this.target = windowLanguage[this.locale];
  }

  async setLanguage(locale: Locale): Promise<void> {
    if (this.settings) await this.saveSettingsPatch({ ui_locale: locale });
    else this.#setLocale(locale);
  }

  async saveSettingsPatch(patch: SettingsPatch): Promise<void> {
    this.#pendingWrites++;
    const save = this.#settingsWrite.then(async () => {
      if (!this.settings) throw new Error(this.text.offline);
      this.took(await this.client.call('patch_settings', { patch }));
    });
    this.#settingsWrite = save.catch(() => {});
    try { await save; } finally { this.#pendingWrites--; }
  }

  /** The settings as the app has them now, whichever command changed them; whether that changes a price. */
  took(saved: Settings): boolean {
    const before = this.settings;
    // The check's figure counts the models at their levels: another one checks again.
    const repriced = estimateModels(saved) !== estimateModels(before);
    if (repriced) this.scan = null;
    // The jobs that follow the settings go on by themselves, or no longer do.
    if (before && saved.translation.auto_resume !== before.translation.auto_resume) void this.#reloadJobs(job => job.pause !== null);
    this.settings = saved;
    this.#setLocale(saved.ui_locale);
    if (repriced) this.onModels();
    return repriced;
  }
  /** Somebody answers in the chat: the model named for it, or the AI that translates. */
  get chats(): boolean {
    const { settings } = this;
    return Boolean(settings && (settings.lead_model || settings.translate_model || settings.ai));
  }

  /** `key`: absent keeps the saved one, empty removes it. */
  async saveCustomServer(url: string, key?: string): Promise<void> {
    this.#pendingWrites++;
    const save = this.#settingsWrite.then(async () => {
      this.took(await this.client.call('set_custom_server', { url, key: key ?? null }));
    });
    this.#settingsWrite = save.catch(() => {});
    try { await save; } finally { this.#pendingWrites--; }
  }

  dismissSetup(): void {
    this.setup = false;
    this.saw('first_setup');
  }

  hasSeen(what: SeenOnce): boolean {
    return readPreference(seenKeys[what]) === '1' || Boolean(this.settings?.seen?.includes(what));
  }
  saw(what: SeenOnce): void {
    writePreference(seenKeys[what], '1');
    this.#keepOnFile();
  }
  /** What only this window's storage knows goes to the settings file, where the app's next version finds it. */
  #keepOnFile(): void {
    if (!this.settings) return;
    const { seen: known = [], theme } = this.settings;
    const patch: SettingsPatch = {};
    const seen = (Object.keys(seenKeys) as SeenOnce[]).filter(what => !known.includes(what) && this.hasSeen(what));
    if (seen.length) patch.seen = [...known, ...seen];
    const picked = readTheme();
    if (!theme && picked) patch.theme = picked;
    if (patch.seen || patch.theme) void this.saveSettingsPatch(patch).catch(() => {});
  }

  reopenSetup(): void {
    if (this.live || this.attaching || this.scanning) return;
    this.close();
    this.setup = true;
  }

  #upsert(job: Job): void {
    const previous = this.jobs.find((candidate) => candidate.id === job.id);
    const next = { ...previous, ...job };
    this.jobs = [next, ...this.jobs.filter(({ id }) => id !== job.id)].sort((a, b) => b.updated_ms - a.updated_ms);
    const { publication } = next;
    if (publication && !publication.changed && (!previous?.publication || previous.publication.changed)) this.#shared(next);
  }

  /** The job's translation is on moru.gg now, by itself or by a press. */
  #shared(job: Job): void {
    this.existing.published(job.modpack, job.target);
    if (job.publication?.sharing) this.#followModShare(job.id);
    // Being there makes a private job's terms eligible.
    void this.sendTermProposals();
  }

  showJob(id: string): void {
    if (!this.#threads.has(id)) this.#threads.set(id, new Thread());
    this.exportHandoffId = null;
    this.jobId = id;
    this.pane = 'lanes';
    this.notice = null;
    // Review changes made before a restart may have left the export behind.
    if (this.jobs.find(job => job.id === id)?.state === 'completed' && this.liveId !== id) void this.refreshExport(id, true);
    this.#leftTurn();
  }

  toggleInspector(): void {
    if (this.narrow) { this.#drawerOpen = !this.#drawerOpen; return; }
    this.#panelClosed = !this.#panelClosed;
    writePreference('moru:inspector', this.#panelClosed ? 'closed' : 'open');
  }

  #showPane(pane: Surface): void {
    this.pane = pane;
    if (this.inspectorCollapsed) this.toggleInspector();
  }

  lastExport(id: string): ExportResult | null {
    const current = this.#lastExports.get(id);
    if (current) return current;
    const directory = this.jobs.find(job => job.id === id)?.export_directory;
    return directory ? {directory, files: []} : null;
  }

  /** What the job's newest export of this session left in the source text; null before one. */
  exportWithheld(id: string): Withheld | null {
    return this.#exportWithheld.get(id) ?? null;
  }

  #keepWithheld(id: string, exported: Pick<ExportResult, 'withheld'>): void {
    if (exported.withheld) this.#exportWithheld.set(id, exported.withheld);
  }

  /** Open the rows a delivery left in the source text in review, alone and picked. */
  async reviewWithheld(id: string, withheld: Withheld): Promise<void> {
    if (this.jobId !== id) this.showJob(id);
    this.close();
    this.#showPane('review');
    await this.reviewDesk?.showWithheld(withheld.rows.map(row => row.id));
  }

  exportManifest(id: string): Promise<ExportResult | null> {
    return this.client.call('export_manifest', { id });
  }

  async exportFiles(id: string, options: ExportOptions): Promise<ExportResult | null> {
    const origin = this.dialog;
    const result = await this.serial(id, () => this.client.call('export_job', { id, options }));
    if (result) {
      if (!result.files.length || !result.directory) throw new Error(this.text.exportNoFiles);
      this.#lastExports.set(id, result);
      this.#keepWithheld(id, result);
      const job = this.jobs.find(item => item.id === id);
      if (job) this.#upsert({...job, export_directory: result.directory, export_automatic: false});
      if (origin?.kind === 'export' && origin.id === id && this.dialog === origin) {
        this.close();
        if (this.jobId === id) {
          this.exportHandoffId = id;
          await tick();
          if (!this.dialog && this.jobId === id) document.querySelector<HTMLButtonElement>('[data-export-path]')?.focus();
        }
      }
    }
    return result;
  }

  /** Save a translated copy of the job's map: a world folder of its own, or a zip to share. */
  async saveMap(id: string, zip: boolean): Promise<MapCopy | null> {
    const saved = await this.serial(id, () => this.client.call('export_map', { id, zip }));
    if (saved) {
      this.mapCopies.set(id, saved);
      this.#keepWithheld(id, saved);
      this.#lastExports.set(id, { directory: saved.directory, files: zip ? [saved.path] : [], automatic: false, open_error: saved.open_error });
      const job = this.jobs.find(item => item.id === id);
      if (job) this.#upsert({ ...job, export_directory: saved.directory, export_automatic: false });
    }
    return saved;
  }

  /** Save only a resource pack covering a map's language-key rows. */
  async saveMapPack(id: string): Promise<MapPack | null> {
    const saved = await this.serial(id, () => this.client.call('export_map_pack', { id }));
    if (saved) {
      this.mapPacks.set(id, saved);
      this.#keepWithheld(id, saved);
      this.#lastExports.set(id, { directory: saved.directory, files: [saved.path], automatic: false, open_error: saved.open_error });
      const job = this.jobs.find(item => item.id === id);
      if (job) this.#upsert({ ...job, export_directory: saved.directory, export_automatic: false });
    }
    return saved;
  }

  /** How many rows of `job`'s map a resource pack alone covers, or null when none. */
  mapPackCoverage(job: Job): { covered: number; total: number; full: boolean } | null {
    if (!job.is_map) return null;
    const savedPack = this.mapPacks.get(job.id);
    const scanned = this.scan?.folder === job.modpack ? this.scan : null;
    const covered = job.after?.pack_rows ?? savedPack?.translated ?? scanned?.map?.pack_rows ?? 0;
    if (covered <= 0) return null;
    const total = Math.max(covered, savedPack?.of ?? job.quality?.rows ?? this.mapCopies.get(job.id)?.translated ?? scanned?.entries ?? covered);
    return { covered, total, full: total > 0 && covered >= total };
  }

  async openExportFolder(id: string): Promise<void> {
    const receipt = this.lastExport(id);
    let open_error: string | null = null;
    try { await this.client.call('open_export_folder', {id}); }
    catch (error) { open_error = errorDetail(error); }
    // An older retry must not attach its result to a newer export.
    if (receipt && this.lastExport(id)?.directory === receipt.directory && (receipt.open_error ?? null) !== open_error) {
      this.#lastExports.set(id, {...receipt, open_error});
    }
  }
  async openInstanceFolder(id: string | null): Promise<void> {
    try { await this.client.call('open_instance_folder', {id}); } catch (error) { this.notify('error', error); }
  }
  async renameJob(id: string, name: string): Promise<void> {
    try { this.#upsert(await this.client.call('rename_job', {id, name})); } catch (error) { this.notify('error', error); }
  }
  /** Whether it was saved. */
  async saveJobLog(job: Job): Promise<boolean> {
    try { return Boolean(await this.client.call('save_job_log', {id:job.id})); }
    catch (error) { this.notify('error', error); return false; }
  }

  /** A translation or a retry of its failed rows runs for this job now. */
  jobRunning(job: Job): boolean {
    return this.liveId === job.id || job.now.state === 'running';
  }

  /** Nothing runs on the job, its mod packs are not still uploading, and its
   * translation is not in its instance: its backup goes with it, so an
   * applied job waits for undo. */
  jobDeletable(job: Job): boolean {
    return !this.jobRunning(job) && !job.applied && !job.publication?.sharing;
  }

  /** Delete jobs behind one native question. Declining deletes nothing; jobs
   * the app kept are counted by cause in one notice. True once the app
   * answered with what it deleted and kept; false when declined or failed. */
  async deleteJobs(ids: string[]): Promise<boolean> {
    if (!ids.length || this.deleting || this.connection !== 'connected') return false;
    this.deleting = true;
    this.notice = null;
    try {
      const { deleted, refused, remote_left = [] } = await this.client.call('delete_jobs', { ids });
      // Before the jobs leave the list: the notice names them.
      const notice = this.#refusalNotice(refused, remote_left);
      // A job that was already gone leaves the list too.
      this.#forgetJobs(new Set([...deleted, ...refused.flatMap(item => item.reason === 'missing' ? [item.id] : [])]));
      if (notice) this.notice = notice;
      return true;
    } catch (error) {
      if (errorDetail(error) !== 'Cancelled by the user.') this.notify('error', error);
      return false;
    } finally {
      this.deleting = false;
    }
  }

  /** Drop what the app kept for deleted jobs; an open one gives way to a new translation. */
  #forgetJobs(ids: Set<string>): void {
    if (!ids.size) return;
    this.jobs = this.jobs.filter(job => !ids.has(job.id));
    for (const id of ids) {
      this.runs.delete(id);
      this.exporting.delete(id);
      this.#threads.delete(id);
      this.#lastExports.delete(id);
      this.#exportWithheld.delete(id);
      this.mapCopies.delete(id);
      this.#refreshAgain.delete(id);
      this.applies.forget(id);
      const timer = this.#refreshTimers.get(id);
      if (timer !== undefined) {
        window.clearTimeout(timer);
        this.#refreshTimers.delete(id);
      }
    }
    if (this.exportHandoffId !== null && ids.has(this.exportHandoffId)) this.exportHandoffId = null;
    if (this.dialog?.id != null && ids.has(this.dialog.id) && jobWindows[this.dialog.kind]) this.close();
    if (this.jobId !== null && ids.has(this.jobId)) this.newJob();
  }

  /** The jobs a deletion kept, counted by cause, and remote batches it could
   * not cancel (the provider may still bill them); raw causes stay in the details. */
  #refusalNotice(refused: JobRefusal[], remoteLeft: NonNullable<JobDeletion['remote_left']>): Notice | null {
    const counts = new Map<Key, number>();
    const details: string[] = [];
    const named = (id: string) => {
      const job = this.jobs.find(item => item.id === id);
      return job ? jobName(job) : id;
    };
    for (const { id, reason, detail } of refused) {
      if (reason === 'missing') continue;
      const key = refusalCopy[reason];
      counts.set(key, (counts.get(key) ?? 0) + 1);
      if (detail) details.push(`${named(id)}: ${detail}`);
    }
    let kept = 0;
    for (const n of counts.values()) kept += n;
    let batches = 0;
    let unverified = 0;
    for (const { id, batches: n, unverified: u = 0, detail } of remoteLeft) {
      batches += n;
      unverified += u;
      if (detail) details.push(`${named(id)}: ${detail}`);
    }
    if (!kept && !batches && !unverified) return null;
    const parts: (readonly [Key, number])[] = kept ? [['notDeleted', kept], ...counts] : [];
    if (batches) parts.push(['batchesLeft', batches]);
    // Tied to the job only by size and time, so never cancelled: they may be someone else's.
    if (unverified) parts.push(['batchesUnverified', unverified]);
    const cause = parts.map(([key, n]) => this.text[key].replace('{n}', this.number(n))).join(' · ');
    return details.length ? { title: 'error', cause, detail: details.join('\n') } : { title: 'error', cause };
  }

  /** 새 번역: a fresh conversation that starts at the pack picker. */
  newJob(): void {
    // A new conversation takes the draft's place: its message in flight stops.
    this.stopTurn(this.#turn, 'left');
    this.#showDraft();
    // A pack picked again is asked about afresh.
    if (this.folder) this.existing.forget(this.folder);
    this.folder = null;
    this.selectedInstance = null;
    this.example = false;
    this.scan = null;
    this.#draft = new Thread();
    this.#focusTranslation();
  }

  #showDraft(): void {
    this.exportHandoffId = null;
    this.jobId = null;
    this.pane = 'lanes';
    this.notice = null;
    this.#leftTurn();
  }

  /** Stop a chat message: nothing more it asks for runs, and its model request ends. */
  stopTurn(turn: Turn | null, cause: TurnStop): void {
    if (!turn || turn.stopped) return;
    turn.stop(cause);
    turn.thread.ended(cause);
    void this.client.call('chat_cancel', { turn: turn.id }).catch(() => {});
  }

  /** The person moved to another conversation than the message in flight. */
  #leftTurn(): void {
    if (this.#turn && this.thread !== this.#turn.thread) this.stopTurn(this.#turn, 'left');
  }

  jobStatus(job: Job): Key {
    if (this.runs.get(job.id)?.error) return 'failed';
    if (job.state === 'running' && this.liveId !== job.id) return 'interrupted';
    return job.state;
  }

  /** The job waits for the person, or for a time it does not have to wait for. */
  canResume(job = this.job): boolean {
    return Boolean(job && !job.is_mock && ['waiting', 'paused', 'needs'].includes(job.now.state));
  }

  /** Take in what a command said about a job. */
  keep(job: Job): void { this.#upsert(job); }

  /** The pack or map that is open now, its check still to come. */
  selected(folder: string, instance: InstanceMetadata | null, example = false): void {
    this.#showDraft();
    this.folder = folder;
    this.selectedInstance = instance;
    this.example = example;
    this.scan = null;
    this.#bindDraft();
  }

  #recordRun(id: string, run: JobRun): void {
    this.runs.delete(id);
    this.runs.set(id, run);
    if (this.runs.size > 12) {
      const oldest = this.runs.keys().next().value;
      if (oldest !== undefined) this.runs.delete(oldest);
    }
  }

  #focusTranslation(): void {
    void tick().then(() => {
      const setup = document.querySelector<HTMLElement>('[data-translation-setup]') ??
        document.querySelector<HTMLElement>('[data-translation-draft]');
      // The start row is docked in view; focusing must not scroll the shell or the pane.
      setup?.focus({ preventScroll: true });
    });
  }

  /** 그래도 번역: the start row takes the place of moru.gg's card for this pack and language. */
  translateAnyway(): void {
    if (this.folder) this.existing.decline(this.folder, this.pair.target);
    this.#focusTranslation();
  }

  async loadLaunchers(): Promise<void> {
    if (this.#launcherLoad) return this.#launcherLoad;
    if (this.launcherBusy || this.connection !== 'connected') return;
    this.#launcherLoad = this.#readLaunchers(() => this.client.call('list_launchers', {}));
    try { await this.#launcherLoad; } finally { this.#launcherLoad = null; }
  }

  async setLauncherRoot(launcher: LauncherId, reset: boolean): Promise<void> {
    if (!this.launcherBusy && this.connection === 'connected') {
      await this.#readLaunchers(() => this.client.call('choose_launcher_root', { launcher, reset }));
    }
  }

  async #readLaunchers(fetch: () => Promise<LauncherList>): Promise<void> {
    this.launcherBusy = true;
    this.launcherError = null;
    try { this.launchers = await fetch(); }
    catch (error) { this.launcherError = errorDetail(error); }
    finally { this.launcherBusy = false; }
  }

  async attach(example = false): Promise<boolean> {
    return this.#attach(() => this.client.call(example ? 'choose_example' : 'choose_folder', {}), example);
  }

  /** Attach a map: its world folder, or the zip it is shared as. */
  async attachMap(zip: boolean): Promise<boolean> {
    return this.#attach(() => this.client.call('choose_map', { zip }), false);
  }

  async attachLauncher(id: string): Promise<boolean> {
    this.launcherError = null;
    return this.#attach(() => this.client.call('select_launcher_instance', { id }), false, true);
  }

  async #attach(pick: () => Promise<string | null>, example: boolean, detected = false): Promise<boolean> {
    if (this.connection !== 'connected' || this.attaching || this.scanning) return false;
    this.notice = null;
    this.attaching = true;
    try {
      const folder = await pick();
      if (!folder) return false;
      this.#showDraft();
      this.folder = folder;
      this.selectedInstance = await this.client.call('selected_instance', {}).catch(() => null);
      // Another pack under a message in flight: what it asked for no longer fits.
      const turn = this.#turn;
      if (turn && !turn.attaching && turn.thread === this.#draft) this.stopTurn(turn, 'pack');
      this.#bindDraft();
      this.example = example;
      this.scan = null;
      return true;
    } catch (error) {
      if (detected) this.launcherError = errorDetail(error);
      else this.notify('error', error);
      return false;
    } finally {
      this.attaching = false;
    }
  }

  /** Check the attached pack; asking again while that same check runs shares its result. */
  scanSelected(): Promise<boolean> {
    const key = this.#checkKey;
    if (this.scanning && this.#check?.key === key) return this.#check.done;
    if (this.connection !== 'connected' || this.attaching || this.scanning) return Promise.resolve(false);
    if (!this.folder) { this.notify('noFolder'); return Promise.resolve(false); }
    if (!this.validPair) { this.notify('invalidPair'); return Promise.resolve(false); }
    this.#checkedKey = key;
    const done = this.#scan();
    this.#check = { key, done };
    return done;
  }

  async #scan(): Promise<boolean> {
    const folder = this.folder;
    const pair = this.pair;
    const models = estimateModels(this.settings);
    this.notice = null;
    this.scan = null;
    this.scanning = true;
    // moru.gg is asked alongside the check; the start row waits briefly for its answer.
    const map = this.selectedInstance?.map ?? false;
    const lookup = this.settings?.check_existing && this.webOrigin && !this.example && !map ? folder : null;
    if (lookup) this.existing.ask(lookup, pair.target);
    try {
      const result = await this.client.call('scan_selected', pair);
      if (lookup) await this.existing.settle(lookup, pair.target);
      if (folder !== this.folder || models !== estimateModels(this.settings)) return false;
      this.scan = result;
      const check = ++this.checkId;
      if (folder && this.settings?.translation.reuse_previous && !this.example && !map) {
        // Arrives after the start row: the row then says what is kept.
        void this.client.call('previous_translation', { folder, ...pair }).then(kept => {
          if (!kept || this.checkId !== check || !this.scan) return;
          const { previous, ...numbers } = kept;
          this.scan = { ...this.scan, ...numbers };
          this.previous = previous && { scan: this.scan, preview: previous };
        }, () => {});
      }
      this.onChecked(result);
      return true;
    } catch (error) {
      this.notify('error', error);
      return false;
    } finally {
      this.scanning = false;
    }
  }

  open(kind: WindowName, id = this.jobId): void {
    this.notice = null;
    if (kind === 'account') { this.openSettings('account'); return; }
    const run = (kind === 'pause' || kind === 'cancel') && this.live && this.liveId === id ? this.live : undefined;
    // A pack or a map is picked for a new translation, whatever job is open.
    this.dialog = { kind, id: kind === 'folder' || kind === 'map' ? null : id, run: run ?? undefined };
  }

  /** Settings is one surface: 계정 in the sidebar and 설정 › 계정 are the same page. */
  openSettings(page: SettingsPage): void {
    this.notice = null;
    this.dialog = { kind: page === 'models' ? 'models' : 'settings', id: this.jobId, page };
  }

  openTools(group: ToolGroup): void {
    this.notice = null;
    this.dialog = { kind: 'toolbox', id: this.jobId, tools: group };
  }

  close(): void { this.dialog = null; }

  notify(title: Key, error?: unknown, cause?: string | null): void {
    if (error == null) { this.notice = { title }; return; }
    const detail = errorText(error);
    this.notice = { title, cause: cause ?? mapCause(detail, this.locale) ?? undefined, detail };
  }

  /** Start the open pack, or go on with a job. The app runs it, whichever window is open; what it says comes through
   * `#watchJobs`. Asking for it is the approval: `order` carries the price that showed. */
  async runTranslation(resumeId: string | null, order: Order): Promise<Job> {
    if (resumeId) {
      const job = await this.client.call('resume_job', { id: resumeId, order });
      this.#upsert(job);
      return job;
    }
    const draft = this.#draft;
    const job = await this.client.call('start_job', { ...this.pair, order });
    this.#upsert(job);
    this.#threads.set(job.id, draft);
    if (this.#draft === draft) this.#draft = new Thread();
    if (this.thread === draft || !this.jobId) this.showJob(job.id);
    // What it was started with is the usual choice from now on.
    void this.saveSettingsPatch({}).catch(() => {});
    return job;
  }

  /** The app's jobs as they go, those that began before this window did included. */
  #watchJobs(): void {
    const hear = (event: JobsEvent) => {
      switch (event.event) {
        case 'job': this.#upsert(event.job); break;
        case 'run': {
          const { id, message } = event;
          let run = this.liveId === id ? this.live : null;
          if (!run || message.event === 'job') {
            this.live = run = new JobRun();
            this.liveId = id;
            this.#recordRun(id, run);
          }
          if (message.event === 'job') this.#upsert(message.job);
          run.accept(message);
          break;
        }
        case 'placed': case 'open': break;
        default: {
          const job = event.event === 'done' ? event.result.job : event.job;
          const run = this.runs.get(job.id);
          if (event.event === 'done') run?.finish(event.result);
          else run?.finish(undefined, event.error);
          if (this.liveId === job.id) { this.live = null; this.liveId = null; }
          this.#upsert(job);
          void this.sendTermProposals();
        }
      }
      for (const tell of this.listeners) tell(event);
    };
    // Ends when another window listens instead; a broken line is taken up again.
    const watch = () => {
      this.client.call('watch_jobs', {}, hear).catch(() => { if (this.connection === 'connected') setTimeout(watch, 2000); });
    };
    watch();
  }

  /** `on: null` follows the settings again. */
  async setAutoResume(id: string, on: boolean | null): Promise<void> {
    try { this.#upsert(await this.client.call('set_auto_resume', { id, on })); }
    catch (error) { this.notify('error', error); }
  }

  #choice = 0;
  /** Leave `scope` out of the checked pack: the choice shows at once, its numbers as soon as the app has them. False
   * when the app could not count it and the choice before stands. */
  async leaveOut(scope: Scope): Promise<boolean> {
    const before = this.checked;
    if (!before) return false;
    const turn = ++this.#choice;
    const show = (scan: Scan, preview = this.previous?.scan === this.scan ? this.previous?.preview ?? null : null) => {
      this.scan = scan;
      this.previous = preview ? { scan, preview } : null;
    };
    const check = this.checkId;
    const stale = () => turn !== this.#choice || check !== this.checkId || !this.checked;
    show({ ...before, scope });
    try {
      const { previous, ...numbers } = await this.client.call('scope_preview', { source: before.source, target: before.target, scope });
      if (!stale()) { show({ ...this.checked!, ...numbers }, previous); this.onChecked(this.scan!); }
      return true;
    } catch (error) {
      if (stale()) return true;
      show(before);
      this.notify('error', error);
      return false;
    }
  }

  /** The pack of a job that is not running, by mod and kind, with what its next run leaves out. */
  jobScope(id: string): Promise<JobScope> {
    return this.serial(id, () => this.client.call('job_scope', { id }));
  }

  /** For the job's next run: a finished job waits for it, paused, and what it translated is not sent again. */
  async setJobScope(id: string, scope: Scope): Promise<Job> {
    const job = await this.serial(id, () => this.client.call('set_job_scope', { id, scope }));
    this.#upsert(job);
    return job;
  }

  async signal(id: string | null, mode: 'pause' | 'cancel'): Promise<void> {
    const run = this.live;
    if (!id || !run || this.liveId !== id || run.signal === 'cancel' || run.signal === mode) return;
    this.notice = null;
    run.signal = mode;
    try {
      await this.client.call(mode === 'pause' ? 'pause_job' : 'cancel_job', { id });
    } catch (error) {
      if (this.live === run && run.signal === mode) {
        run.signal = null;
        this.notify('error', error);
      }
    }
  }

  async signIn(): Promise<boolean> {
    if (this.#webWait || this.signingOut || !this.webOrigin) return false;
    const id = crypto.randomUUID();
    let wake!: () => void;
    const cancelled = new Promise<null>(resolve => { wake = () => resolve(null); });
    this.#webWait = { id, cancel: wake };
    this.signingIn = true;
    let timer: number | undefined;
    try {
      const deadline = new Promise<never>((_, reject) => {
        timer = window.setTimeout(() => {
          if (this.#webWait?.id !== id) return;
          this.#cancelWebAttempt(id);
          reject(new Error(this.text.signinTimedOut));
        }, 305_000);
      });
      const login = this.#lastWebCancel.then(() => this.#webWait?.id === id
        ? this.client.call('login_web', { attemptId: id }) : null);
      const account = await Promise.race([login, cancelled, deadline]);
      if (this.#webWait?.id !== id || !account) return false;
      this.account = account;
      return true;
    } catch (error) {
      if (this.#webWait?.id !== id) return false;
      throw error;
    } finally {
      window.clearTimeout(timer);
      if (this.#webWait?.id === id) { this.#webWait = null; this.signingIn = false; }
    }
  }

  cancelSignIn(): void {
    const wait = this.#webWait;
    if (!wait) return;
    this.#webWait = null;
    this.signingIn = false;
    wait.cancel();
    this.#cancelWebAttempt(wait.id);
  }

  #cancelWebAttempt(id: string): void {
    const ack = this.client.call('cancel_web_login', { attemptId: id }).catch(error => {
      if (!this.signingIn) this.notify('error', error);
    });
    this.#lastWebCancel = Promise.all([this.#lastWebCancel, ack]).then(() => {});
  }

  async signOut(): Promise<void> {
    if (this.signingIn || this.signingOut) return;
    this.signingOut = true;
    try { await this.client.call('logout_web', {}); this.account = null; }
    finally { this.signingOut = false; }
  }

  async joinDiscord(): Promise<void> {
    try { await this.client.call('join_community', {}); }
    catch (error) { this.notify('error', error); }
  }

  async manageChatGptUsage(): Promise<void> {
    try { await this.client.call('open_provider_page', { page: 'chatgpt_usage' }); }
    catch (error) { this.notify('providerPageError', error); }
  }

  /** Where the account behind a `provider/model` id is topped up. */
  async openBilling(model: string): Promise<void> {
    const page = billingPage(model);
    if (!page) return;
    try { await this.client.call('open_provider_page', { page }); }
    catch (error) { this.notify('providerPageError', error); }
  }

  /** Mod packs still uploading after a publication returned: the receipt
   * updates once they are done, whatever the window does meanwhile. */
  #followModShare(id: string): void {
    if (this.#modShares.has(id)) return;
    this.#modShares.add(id);
    void this.client.call('await_mod_share', { id })
      .then(publication => {
        const job = this.jobs.find(item => item.id === id);
        // The saved receipt no longer lists what the upload left behind.
        if (job && publication) this.#upsert({ ...job, publication: { withheld: job.publication?.withheld, ...publication } });
      })
      .catch(() => this.#reloadJob(id))
      .finally(() => this.#modShares.delete(id));
  }

  async openPack(id: string): Promise<void> {
    await this.client.call('open_pack', { id });
  }

  doCommand(command: Command): void {
    switch (command) {
      case 'translate':
        this.#showDraft();
        this.close();
        if (this.folder && !this.checked) void this.checkPack();
        else this.#focusTranslation();
        break;
      case 'folder': void this.choosePack(); break;
      case 'packs': this.open('folder'); break;
      case 'scan': this.#showDraft(); void this.scanSelected(); break;
      case 'pause':
        if (this.live) void this.signal(this.liveId, 'pause');
        else this.notify('noJob');
        break;
      case 'resume':
        if (this.job && this.canResume()) {
          this.close();
          this.runTranslation(this.job.id, {}).catch(error => this.notify('error', error));
        } else this.notify('noJob');
        break;
      case 'review':
        // A running job keeps its run view; review opens once it settles.
        if (this.reviewDesk) this.#showPane('review');
        else if (this.job) this.#showPane('lanes');
        else this.notify('noJob');
        break;
      case 'export': this.open('export'); break;
      case 'publish': this.open('publish'); break;
      case 'logs': this.#showPane('log'); break;
      case 'map': case 'toolbox': this.open(command); break;
      case 'models': this.open('models'); break;
      case 'settings': this.open('settings'); break;
      case 'account': this.open('account'); break;
    }
  }

  /** Slash commands that can do something now. */
  get commands(): Command[] {
    const job = this.job;
    return actions.map(([id]) => id).filter(id => {
      switch (id) {
        case 'translate': return !this.live;
        case 'folder': case 'packs': case 'map': return !this.attaching && !this.scanning;
        case 'scan': return Boolean(this.folder) && !this.attaching && !this.scanning;
        case 'pause': return Boolean(this.live?.canInterrupt && !this.live.signal);
        case 'resume': return this.canResume();
        case 'review': return this.reviewDesk !== null;
        case 'export': return job?.state === 'completed';
        case 'publish': return job?.state === 'completed' && !job.is_example && !job.is_mock && !job.taken;
        case 'logs': return Boolean(this.run?.log.length);
        default: return true;
      }
    });
  }

  /** Pending translate requests in the draft show the pack picked for them; later picks leave them alone. */
  #bindDraft(): void {
    const path = this.folder;
    if (!path) return;
    for (const entry of this.#draft.entries) {
      if (entry.kind === 'user' && entry.pack === undefined && packIntent(entry.text)?.translate) entry.pack = { path, name: this.folderName };
    }
  }

  /** The job a conversation is about; null for a new translation. */
  jobOf(thread: Thread): string | null {
    for (const [id, item] of this.#threads) if (item === thread) return id;
    return null;
  }

  /** Attach a pack, from the launcher list or the folder picker, and check it right away. */
  async choosePack(id?: string): Promise<boolean> {
    const attached = id === undefined ? await this.attach() : await this.attachLauncher(id);
    if (attached) await this.checkPack();
    return attached;
  }

  /** Attach a map from the map window, which closes, and check it right away. */
  async chooseMap(zip: boolean): Promise<boolean> {
    const origin = this.dialog;
    const attached = await this.attachMap(zip);
    if (attached) {
      if (this.dialog === origin) this.close();
      await this.checkPack();
    }
    return attached;
  }

  /** Check a pack as soon as it is picked, then land on 번역 시작. */
  async checkPack(): Promise<void> {
    const folder = this.folder;
    if (!folder || !this.validPair || !await this.scanSelected()) return;
    if (this.folder !== folder || this.jobId || this.dialog) return;
    // Someone typing meanwhile keeps their caret.
    const active = document.activeElement;
    if (!(active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement)) this.#focusTranslation();
  }

  /** A pick in the 설치된 모드팩 window closes it and checks the pack. */
  async finishPackPick(request: DialogRequest): Promise<void> {
    if (this.dialog !== request) return;
    this.close();
    await this.checkPack();
  }

  async #submitPack(intent: PackIntent, text: string): Promise<void> {
    const previous = this.dialog;
    const thread = this.thread;
    if (intent.translate && intent.query && !this.launchers) await this.loadLaunchers();
    if (previous !== this.dialog || thread !== this.thread || this.attaching) return;
    const matches = matchingPacks(this.launchers?.instances ?? [], intent.query);
    if (intent.translate) {
      this.#draft.text('user', text);
      // Without a name the draft answers: its picker, or the start row of the attached pack.
      if (!intent.query) { this.#bindDraft(); this.doCommand('translate'); return; }
      // Duplicate names across launchers always require a choice, and a check
      // in flight keeps its pack: the picker opens on the name instead.
      if (matches.length === 1 && !this.scanning && await this.choosePack(matches[0]!.id)) return;
    }
    this.notice = null;
    this.dialog = { kind: 'folder', id: null, text: intent.query };
  }

  submit(input: string): void {
    const text = input.trim();
    if (!text || this.connection !== 'connected') return;
    const command = text.startsWith('/');
    // The chat model's question takes what the person types.
    const asking = this.thread.asking;
    if (asking && !command) {
      this.thread.text('user', text);
      asking.choose(text);
      return;
    }
    // A chat model reads every message; these patterns are the direct controls without one.
    const direct = command || !this.settings?.lead_model;
    if (direct && isReviewRequest(text)) {
      if (!this.reviewDesk) { this.notify('noJob'); return; }
      this.thread.text('user', text);
      this.#showPane('review');
      return;
    }
    const intent = direct ? packIntent(text) : null;
    if (intent) { void this.#submitPack(intent, text); return; }
    if (command) {
      const resolved = resolveCommand(text, this.commands);
      if (resolved) this.doCommand(resolved);
      else this.notify('unknownCommand');
      return;
    }
    this.#submitChat(text);
  }

  #submitChat(text: string): void {
    if (!this.chats) {
      if (text.toLocaleLowerCase() === this.text.examplePrompt.toLocaleLowerCase()) {
        this.#draft.text('user', text);
        this.doCommand('translate');
      } else this.notify('noChatModel');
      return;
    }
    void this.sendChat(text);
  }

  /** One chat message. A paid model asks once in a native prompt. The model's
   * tools run here with the calls the buttons make; spending, publishing and
   * deleting still ask in native dialogs only the person answers. */
  async sendChat(text: string): Promise<void> {
    const thread = this.thread;
    if (!this.chats || thread.inFlight) return;
    this.notice = null;
    const jobId = this.jobOf(thread);
    const state = chatState(this, jobId);
    const turn = new Turn(thread, jobId, jobId ? null : this.folder, { ...this.pair });
    this.stopTurn(this.#turn, 'left');
    this.#turn = turn;
    // The message keeps the pack it was sent about, whatever is picked later.
    const sent = thread.text('user', text, !jobId && this.folder ? { path: this.folder, name: this.folderName } : null);
    thread.inFlight = true;
    try {
      const result = await this.client.call('chat', { text, id: thread.session, state, turn: turn.id }, (message) => {
        if (message.event === 'allowed') this.#allowChat(message.models);
        // A stopped message adds nothing more; a call already on its way is turned down.
        else if (turn.stopped) {
          if (message.event === 'call') void this.client.call('chat_reply', { call: message.call, reply: stopReply(turn.stopped) }).catch(() => {});
        }
        else if (message.event === 'text') thread.append(message.text);
        else if (message.event === 'call') void this.#runTool(turn, message);
        else thread.tool(ToolCard.refused(message.tool, message.error));
      });
      thread.session = result.id;
    } catch (error) {
      const detail = errorText(error);
      // Declining the prompt sent nothing, so the message never left.
      if (detail === 'Cancelled by the user.') thread.drop(sent);
      // A message the person stopped by moving on says nothing more.
      else if (!detail.startsWith('chat-cancelled:') && this.thread === thread) this.notice = chatNotice(detail);
    } finally {
      if (this.#turn === turn) this.#turn = null;
      thread.inFlight = false;
      // A chat that stopped no longer waits for its question.
      thread.asking?.choose(null);
      thread.asking = null;
    }
  }

  /** Run a tool call with the same calls the buttons make, then answer the chat. */
  async #runTool(turn: Turn, message: ChatCall): Promise<void> {
    const card = new ToolCard(message.tool, message.args);
    turn.thread.tool(card);
    turn.track(card);
    const reply = await runTool(this, turn, card);
    card.settle(reply);
    // A chat that stopped waiting has nothing to answer.
    await this.client.call('chat_reply', { call: message.call, reply }).catch(() => {});
  }

  #allowChat(models: string[]): void {
    if (!this.settings) return;
    const approved = new Set([...this.settings.approved_chat_models, ...models]);
    this.settings = { ...this.settings, approved_chat_models: [...approved].sort() };
  }
}

const chatCauses: Record<string, Key> = {
  'chat-length': 'chatLength', 'chat-model': 'chatUnfit', 'chat-timeout': 'chatTimeout', 'chat-limit': 'chatLimit',
  'chat-stopped': 'chatStopped', 'chat-empty': 'chatEmpty', 'chat-connect': 'chatConnect',
};
/** A chat error as its cause in the person's language; the raw text stays in the details. */
export function chatNotice(detail: string): Notice {
  const code = /^(chat-[a-z]+): /.exec(detail)?.[1];
  if (!code || !Object.hasOwn(chatCauses, code)) return { title: 'error', detail };
  return { title: chatCauses[code]!, detail: detail.slice(code.length + 2) };
}

export function jobName(job: Job): string { return job.display_name ?? job.instance?.name ?? basename(job.modpack); }
/** What a check's prices count besides the pack and pair: who does the work, at which level, and how much is reviewed. */
function estimateModels(settings: Settings | null): string {
  if (!settings) return '';
  const { ai, review, translate_model, terms_model, pictures_model = '', review_model, review_merge_model, model_efforts: levels, fallbacks, translation } = settings;
  return JSON.stringify([ai, review, fallbacks, translation.curate_terms, translation.term_questions, translation.budget_usd,
    ...[translate_model, terms_model, pictures_model, review_model, review_merge_model].flatMap(model => [model, levels[model]])]);
}
