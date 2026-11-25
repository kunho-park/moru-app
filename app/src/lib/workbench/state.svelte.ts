import { tick } from 'svelte';
import { SvelteMap } from 'svelte/reactivity';
import { copy, gameLocales, locales, type Key } from './copy';
import {
  basename, errorDetail,
  type Account, type ChatAction, type DesktopClient, type Job, type JobEvent, type LanguagePair, type LauncherId, type LauncherList, type ExportResult, type InstanceMetadata,
  type Locale, type Scan, type Settings, type ExportOptions,
} from './ipc';
import { JobRun } from './run.svelte';
import { ReviewDesk } from './ReviewDesk.svelte';
import { isReviewRequest } from './reviewCopy';
import { matchingPacks, packIntent, type PackIntent } from './packIntent';

export type Surface = 'lanes' | 'review' | 'log' | 'publish';
export type WindowName = 'settings' | 'models' | 'account' | 'export' | 'publish' | 'folder' | 'pause' | 'cancel' | 'chat' | 'pictures' | 'world' | 'toolbox';
export type DialogRequest = { kind: WindowName; id: string | null; text?: string; translateAfterPick?: boolean; run?: JobRun };
export type Notice = { title: Key; detail?: string };
export const actions = [
  ['translate', '번역', 'start'], ['folder', '폴더', 'chooseFolder'], ['scan', '확인', 'scan'],
  ['packs', '모드팩', 'installedPacks'],
  ['pause', '일시정지', 'pause'], ['resume', '이어서', 'resume'], ['review', '검수', 'review'],
  ['export', '내보내기', 'export'], ['publish', '올리기', 'publish'], ['logs', '로그', 'log'],
  ['models', '모델', 'models'], ['settings', '설정', 'settings'], ['account', '로그인', 'account'],
  ['pictures', '이미지', 'pictures'], ['world', '월드', 'world'],
  ['toolbox', '도구', 'toolbox'],
] as const satisfies readonly (readonly [string, string, Key])[];
export type Command = typeof actions[number][0];
export const toolLabel: Record<ChatAction, Key> = {
  choose_folder: 'chooseFolder', scan: 'scan', start: 'start', pause: 'pause', resume: 'resume',
  review: 'review', export: 'export', publish: 'publish', settings: 'settings', account: 'account',
  pictures: 'pictures', world: 'world',
  toolbox: 'toolbox',
};

type Entry = { id: number; at: number } & (
  { kind: 'user' | 'assistant'; text: string } | { kind: 'action'; action: ChatAction }
);
class Thread {
  session: string | null = null;
  inFlight = $state(false);
  entries = $state<Entry[]>([]);
  #next = 0;

  text(kind: 'user' | 'assistant', text: string): void {
    this.entries.push({ id: ++this.#next, at: Date.now(), kind, text });
  }
  append(text: string): void {
    const last = this.entries.at(-1);
    if (last?.kind === 'assistant') last.text += text;
    else this.text('assistant', text);
  }
  action(action: ChatAction): void {
    this.entries.push({ id: ++this.#next, at: Date.now(), kind: 'action', action });
  }
}

function readPreference(key: string): string | null {
  try { return localStorage.getItem(key); } catch { return null; }
}
function writePreference(key: string, value: string): void {
  try { localStorage.setItem(key, value); } catch { /* UI preferences are optional. */ }
}
const localeKey = 'moru:display-language';
const setupKey = 'moru:first-setup-dismissed';
const normalizeLocale = (value: string) => value.trim().toLowerCase().replaceAll('-', '_');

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
  checked = $derived(this.scan?.folder === this.folder && this.scan?.source === this.pair.source &&
    this.scan?.target === this.pair.target ? this.scan : null);
  attaching = $state(false);
  scanning = $state(false);
  live = $state<JobRun | null>(null);
  liveId = $state<string | null>(null);
  runs = new SvelteMap<string, JobRun>();
  run = $derived(this.jobId ? this.runs.get(this.jobId) ?? null : this.liveId ? null : this.live);
  pane = $state<Surface>('lanes');
  inspectorCollapsed = $state(readPreference('moru:inspector') === 'closed');
  #reviewId = $derived(this.job && this.liveId !== this.job.id && this.job.state !== 'running' ? this.job.id : null);
  reviewDesk = $derived.by(() => this.#reviewId ? new ReviewDesk(this.client, this.#reviewId) : null);
  #lastExports = new SvelteMap<string, ExportResult>();
  exportHandoffId = $state<string | null>(null);
  dialog = $state.raw<DialogRequest | null>(null);
  setup = $state(false);
  #draft = new Thread();
  #threads = new SvelteMap<string, Thread>();
  thread = $derived(this.jobId ? this.#threads.get(this.jobId) ?? this.#draft : this.#draft);
  #allowedChat = new Set<string>();

  constructor(client: DesktopClient) {
    this.client = client;
    const stored = readPreference(localeKey);
    if (stored && Object.hasOwn(locales, stored)) this.locale = stored as Locale;
  }

  number(value: number): string { return this.#number.format(value); }
  money(value: number): string { return this.#money.format(value); }
  date(value: number): string { return this.#date.format(value); }
  time(value: number): string { return this.#clock.format(value); }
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
      this.version = initial.version;
      this.previewBuild = initial.preview;
      this.webOrigin = initial.web_origin;
      this.folder = initial.selected_folder;
      this.selectedInstance = initial.selected_instance;
      this.example = initial.selected_is_example ?? false;
      this.settings = initial.settings;
      this.account = initial.account;
      this.#setLocale(initial.settings.ui_locale);
      this.setup = !initial.settings.translate_model && !initial.jobs.length && !readPreference(setupKey);
      this.connection = 'connected';
      void this.loadLaunchers();
    } catch (problem) {
      this.bootProblem = errorDetail(problem);
      this.connection = 'error';
    }
  }

  #setLocale(locale: Locale): void {
    this.locale = Object.hasOwn(locales, locale) ? locale : 'ko';
    writePreference(localeKey, this.locale);
  }

  async setLanguage(locale: Locale): Promise<void> {
    if (this.settings) await this.saveSettingsPatch({ ui_locale: locale });
    else this.#setLocale(locale);
  }

  async saveSettingsPatch(patch: Partial<Settings>): Promise<void> {
    this.#pendingWrites++;
    const save = this.#settingsWrite.then(async () => {
      if (!this.settings) throw new Error(this.text.offline);
      const saved = await this.client.call('save_settings', { settings: { ...this.settings, ...patch } });
      if (saved.translate_model !== this.settings.translate_model) this.scan = null;
      this.settings = saved;
      this.#setLocale(saved.ui_locale);
    });
    this.#settingsWrite = save.catch(() => {});
    try { await save; } finally { this.#pendingWrites--; }
  }

  dismissSetup(): void {
    this.setup = false;
    writePreference(setupKey, '1');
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
  }

  showJob(id: string): void {
    if (!this.#threads.has(id)) this.#threads.set(id, new Thread());
    this.exportHandoffId = null;
    this.jobId = id;
    this.pane = 'lanes';
    this.notice = null;
  }

  toggleInspector(): void {
    this.inspectorCollapsed = !this.inspectorCollapsed;
    writePreference('moru:inspector', this.inspectorCollapsed ? 'closed' : 'open');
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

  exportManifest(id: string): Promise<ExportResult | null> {
    return this.client.call('export_manifest', { id });
  }

  async exportFiles(id: string, options: ExportOptions): Promise<ExportResult | null> {
    const origin = this.dialog;
    const result = await this.client.call('export_job', { id, options });
    if (result) {
      if (!result.files.length || !result.directory) throw new Error(this.text.exportNoFiles);
      this.#lastExports.set(id, result);
      const job = this.jobs.find(item => item.id === id);
      if (job) this.#upsert({...job, export_directory: result.directory});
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
  async saveJobLog(job: Job): Promise<void> {
    try { if (await this.client.call('save_job_log', {id:job.id})) this.notify('saved'); }
    catch (error) { this.notify('error', error); }
  }

  newJob(): void {
    this.exportHandoffId = null;
    this.jobId = null;
    this.pane = 'lanes';
    this.notice = null;
  }

  jobStatus(job: Job): Key {
    if (this.runs.get(job.id)?.error) return 'failed';
    if (job.state === 'running' && this.liveId !== job.id) return 'interrupted';
    return job.state;
  }

  canResume(job = this.job): boolean {
    return Boolean(job && !job.is_mock && !this.live && (job.state === 'paused' || job.state === 'running'));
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
      setup?.focus();
    });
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
      this.newJob();
      this.folder = folder;
      this.selectedInstance = await this.client.call('selected_instance', {}).catch(() => null);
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

  async scanSelected(): Promise<boolean> {
    if (this.connection !== 'connected' || this.attaching || this.scanning) return false;
    if (!this.folder) { this.notify('noFolder'); return false; }
    if (!this.validPair) { this.notify('invalidPair'); return false; }
    const folder = this.folder;
    const pair = this.pair;
    const model = this.settings?.translate_model;
    this.notice = null;
    this.scan = null;
    this.scanning = true;
    try {
      const result = await this.client.call('scan_selected', pair);
      if (folder !== this.folder || model !== this.settings?.translate_model) return false;
      this.scan = result;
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
    if (kind === 'publish' && id && this.jobs.some(item => item.id === id)) {
      if (this.jobId !== id) this.showJob(id);
      this.close(); this.#showPane('publish'); return;
    }
    const run = (kind === 'pause' || kind === 'cancel') && this.live && this.liveId === id ? this.live : undefined;
    this.dialog = { kind, id, run: run ?? undefined };
  }

  close(): void { this.dialog = null; }

  notify(title: Key, error?: unknown): void {
    this.notice = error == null ? { title } : { title, detail: errorDetail(error) };
  }

  async runTranslation(resumeId: string | null, allowUpload: boolean): Promise<void> {
    if (this.live || this.connection !== 'connected') return;
    const resume = resumeId ? this.jobs.find(({ id }) => id === resumeId) : null;
    if (resumeId ? !resume || !this.canResume(resume) : !this.checked?.entries || !this.settings?.translate_model) return;
    const example = resume ? resume.is_example : this.example;
    allowUpload = allowUpload && !example && (!resume || resume.auto_publish) && Boolean(this.settings?.auto_upload && this.webOrigin);
    const run = new JobRun();
    const draft = this.#draft;
    let id = resumeId;
    this.live = run;
    this.liveId = id;
    this.close();
    this.notice = null;
    if (id) {
      this.#recordRun(id, run);
      this.showJob(id);
    } else this.newJob();
    const accept = (message: JobEvent) => {
      if (run.ended !== null) return;
      if (message.event === 'job') {
        id = message.job.id;
        this.liveId = id;
        this.#upsert(message.job);
        if (!resumeId) {
          this.#threads.set(id, draft);
          this.#draft = new Thread();
        }
        if (!resumeId) this.#recordRun(id, run);
        this.showJob(id);
      }
      run.accept(message);
      if (message.event === 'job' && run.signal) void this.#deliverSignal(run, run.signal);
    };
    try {
      const result = resumeId
        ? await this.client.call('resume_job', { id: resumeId, allowUpload }, accept)
        : await this.client.call('start_job', { ...this.pair, allowUpload }, accept);
      run.finish(result);
      this.#upsert(result.job);
      if (result.publication) this.#upsert({ ...result.job, publication: result.publication });
    } catch (error) {
      run.finish(undefined, errorDetail(error));
      if (!id) this.notify('error', error);
    } finally {
      if (this.dialog?.run === run) this.close();
      this.live = null;
      this.liveId = null;
    }
  }

  async signal(id: string | null, mode: 'pause' | 'cancel'): Promise<void> {
    const run = this.live;
    if (!run?.canInterrupt || this.liveId !== id || run.signal === 'cancel' || run.signal === mode) return;
    this.notice = null;
    run.signal = mode;
    if (run.controlId) await this.#deliverSignal(run, mode);
  }

  async #deliverSignal(run: JobRun, mode: 'pause' | 'cancel'): Promise<void> {
    const id = run.controlId;
    if (!id || run.ended !== null) return;
    try {
      await this.client.call(mode === 'pause' ? 'pause_job' : 'cancel_job', { id });
    } catch (error) {
      if (this.live === run && run.signal === mode && run.canInterrupt) {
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

  async publish(job: Job): Promise<void> {
    if (job.is_example || job.is_mock || job.publication || job.publication_pending || job.state !== 'completed') return;
    try {
      const publication = await this.client.call('publish_job', { id: job.id });
      this.#upsert({ ...job, publication, publication_pending: false });
    } catch (error) {
      // Registration may have succeeded even if its response was lost.
      const state = await this.client.call('workspace_state', {}).catch(() => null);
      const latest = state?.jobs.find(item => item.id === job.id);
      if (latest) this.#upsert(latest);
      throw error;
    }
  }

  async openPack(id: string): Promise<void> {
    await this.client.call('open_pack', { id });
  }

  doCommand(command: Command): void {
    switch (command) {
      case 'translate':
        this.newJob();
        this.close();
        this.#focusTranslation();
        break;
      case 'folder': void this.attach(); break;
      case 'packs': this.open('folder'); break;
      case 'scan': this.newJob(); void this.scanSelected(); break;
      case 'pause':
        if (this.live) void this.signal(this.liveId, 'pause');
        else this.notify('noJob');
        break;
      case 'resume':
        if (this.canResume()) { this.close(); this.#focusTranslation(); }
        else this.notify('noJob');
        break;
      case 'review': this.#showPane('review'); break;
      case 'export': this.open('export'); break;
      case 'publish': this.open('publish'); break;
      case 'logs': this.#showPane('log'); break;
      case 'pictures': case 'world': case 'toolbox': this.open(command); break;
      case 'models': this.open('models'); break;
      case 'settings': this.open('settings'); break;
      case 'account': this.open('account'); break;
    }
  }

  tool(action: ChatAction): void {
    switch (action) {
      case 'choose_folder': this.open('folder'); break;
      case 'scan': this.doCommand('scan'); break;
      case 'start': this.doCommand('translate'); break;
      case 'pause': this.open('pause', this.liveId); break;
      case 'resume': this.doCommand('resume'); break;
      case 'review': this.doCommand('review'); break;
      case 'export': this.open('export'); break;
      case 'publish': this.open('publish'); break;
      case 'pictures': case 'world': case 'toolbox': this.open(action); break;
      case 'settings': this.open('settings'); break;
      case 'account': this.open('account'); break;
    }
  }

  async finishPackPick(request: DialogRequest): Promise<void> {
    if (this.dialog !== request) return;
    if (!request.translateAfterPick) { this.close(); return; }
    if (await this.scanSelected() && this.dialog === request) { this.close(); this.#focusTranslation(); }
  }

  async #submitPack(intent: PackIntent, text: string): Promise<void> {
    const previous = this.dialog;
    const thread = this.thread;
    if (intent.translate && intent.query && !this.launchers) await this.loadLaunchers();
    if (previous !== this.dialog || thread !== this.thread || this.attaching || this.scanning) return;
    const matches = matchingPacks(this.launchers?.instances ?? [], intent.query);
    if (!intent.explicit && !matches.length && this.settings?.lead_model) { this.#submitChat(text); return; }
    if (intent.translate) {
      this.#draft.text('user', text);
      if (!intent.query && this.folder) { this.doCommand('translate'); return; }
    }
    const request: DialogRequest = { kind: 'folder', id: null, text: intent.query, translateAfterPick: intent.translate };
    this.notice = null;
    this.dialog = request;
    // Duplicate names across launchers always require a choice.
    if (intent.translate && matches.length === 1 && await this.attachLauncher(matches[0]!.id)) await this.finishPackPick(request);
  }

  submit(input: string): void {
    const text = input.trim();
    if (!text || this.connection !== 'connected') return;
    if (isReviewRequest(text)) {
      if (!this.reviewDesk) { this.notify('noJob'); return; }
      this.thread.text('user', text);
      this.#showPane('review');
      this.reviewDesk.requestAI();
      return;
    }
    const intent = packIntent(text);
    if (intent) { void this.#submitPack(intent, text); return; }
    if (text.startsWith('/')) {
      const match = actions.find(([english, korean]) => text === `/${english}` || text === `/${korean}`);
      if (match) this.doCommand(match[0]);
      else this.notify('unknownCommand');
      return;
    }
    this.#submitChat(text);
  }

  #submitChat(text: string): void {
    const model = this.settings?.lead_model;
    if (!model) {
      if (text.toLocaleLowerCase() === this.text.examplePrompt.toLocaleLowerCase()) {
        this.#draft.text('user', text);
        this.doCommand('translate');
      } else this.notify('noChatModel');
      return;
    }
    if (this.thread.inFlight) return;
    if (!this.#allowedChat.has(model)) {
      this.open('chat');
      this.dialog = { kind: 'chat', id: this.jobId, text };
    } else void this.sendChat(text);
  }

  async sendChat(text: string): Promise<void> {
    const model = this.settings?.lead_model;
    const thread = this.thread;
    if (!model || thread.inFlight) return;
    this.#allowedChat.add(model);
    this.close();
    this.notice = null;
    thread.text('user', text);
    thread.inFlight = true;
    try {
      const result = await this.client.call('chat', { text, id: thread.session }, (message) => {
        if (message.event === 'text') thread.append(message.text);
        else {
          thread.action(message.action);
          if (!this.dialog && this.thread === thread) this.tool(message.action);
        }
      });
      thread.session = result.id;
    } catch (error) {
      if (this.thread === thread) this.notify('error', error);
    } finally {
      thread.inFlight = false;
    }
  }
}

export function jobName(job: Job): string { return job.display_name ?? job.instance?.name ?? basename(job.modpack); }
export function estimate(scan: Scan | null): { low: number; high: number } | null {
  const low = scan?.estimate_expected_usd;
  const high = scan?.estimate_conservative_usd;
  if (low == null && high == null) return null;
  return { low: low ?? high!, high: high ?? low! };
}
