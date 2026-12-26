import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import {
  usualPreset, type ChatRun, type ChatRunOf, type CheckView, type ConnectView, type Cost, type DoneView, type Flow, type FollowUp,
  type JobCard, type JobStatus, type LiveTerm, type Looked, type NeedView, type Offer, type OtherAi, type PackFacts, type PackRow, type PacksView, type Payer, type Problem,
  type StageId, type StageView, type StartView, type Step, type Switch, type WorkView,
} from './flow';
import { JobProgress, type KeptProgress } from './flowProgress.svelte';
import {
  basename, errorText, signInCause, type AiConnection, type CodexStep, type DropEvent, type ExistingTranslation, type InstanceMetadata, type Job, type JobAi, type JobFacts, type JobNeed,
  type JobsEvent, type LauncherId, type MapPicture, type MapResourcePack, type MapWay, type Order, type Preset, type Quote, type ReviewRow, type Sample, type Scan, type Scope,
  type ScopePreview, type SpeechLevel, type StepView, type TermStyle, type TextKind,
} from './ipc';
import { isAccount, isLocalModel } from './providers';
import { passingRows } from './publication';
import { kindRows, leavesOut, mapWayOf, pickWay, picturesLeftOut } from './scope';
import { translatedPictureIds } from './mapPictures';
import { openReason } from './reviewText';
import { readPreference, writePreference, type WorkbenchState } from './state.svelte';

const fixes: Record<JobNeed, NeedView['fix']> = {
  approval: 'see_price', budget: 'see_price', credit: 'top_up', sign_in: 'sign_in', model: 'choose_ai', folder: 'find_folder', map_pack: 'find_pack',
  version: 'other_pack', nothing: 'other_pack', batch: 'resume', disk: 'check_again', trouble: 'resume',
};

/** The app writes `code: words`; everything else is its raw text alone. */
export function problemOf(error: unknown): Problem {
  const detail = errorText(error);
  const code = /^([a-z][a-z-]*[a-z]): /.exec(detail)?.[1];
  return { code: code ?? 'failed', detail };
}

const follow = (step: StepView | undefined): FollowUp => ({
  state: step?.state ?? 'off', hold: step?.hold ?? null, at: step?.at_ms ?? null, problem: step?.error ? problemOf(step.error) : null,
});

const progressKey = 'moru:job-progress';

type Look = {
  pack: PackFacts;
  scan: Scan | null;
  shared: ExistingTranslation | null;
  previous: ScopePreview['previous'];
  /** The translation of the map on moru.gg that the job keeps the lines of. */
  keep: string | null;
  /** What a job that is finished has to do on it by now. */
  rest: Quote | null;
  view: Looked;
};
/** What a finished job's screen reads once it opens. */
type Finished = {
  play: 'start' | 'open' | null;
  applied: DoneView['applied'];
  left: ReviewRow[];
  review: Priced | null;
  retry: Priced | null;
  expandMap: { quote: Priced; stays: Record<string, number> } | null;
  /** Reading the pictures no model could read. */
  pictures: Priced | null;
  samples: Sample[];
  picture: MapPicture | null;
  /** What is in the game has other lines than the job by now. */
  behind: boolean;
  files: DoneView['files'];
};
/** What something would cost, or why nobody can say. */
type Priced = { quote: Quote; problem: null } | { quote: null; problem: Problem };

/** The one-click flow on the app itself. Jobs run in the app; this only tells them what the person pressed and shows what
 * they say. */
export class LiveFlow implements Flow {
  step = $state<Step>('packs');
  #found = $state.raw<AiConnection[] | null>(null);
  #signIn = $state.raw<ConnectView['signIn']>(null);
  #trying = $state.raw<ConnectView['trying']>(null);
  #attempt: { id: string; provider: string } | null = null;
  #opening = $state<string | null>(null);
  #over = $state(false);
  calls = $state(0);
  #problem = $state.raw<Problem | null>(null);
  #shared = new SvelteMap<string, ExistingTranslation | null>();
  #look = $state.raw<Look | null>(null);
  #turn = 0;
  /** What the person switched on the first screen, good while the settings say what they said then. */
  #switched = $state.raw<Partial<Record<Switch, { on: boolean; usual: boolean }>>>({});
  #counting = $state(false);
  #recounting: Promise<void> | null = null;
  #mapPackBusy = $state(false);
  #beginning = $state(false);
  #job = $state<string | null>(null);
  #progress = new SvelteMap<string, JobProgress>();
  #unseen = new SvelteSet<string>();
  #stopping = $state.raw<{ id: string; how: 'pause' | 'cancel' } | null>(null);
  /** What is left of a job that has to show its price first. */
  #rest = new SvelteMap<string, Quote>();
  #others = new SvelteMap<string, JobAi[]>();
  /** A job that needs an AI while the person chooses one. */
  #wantsAi: string | null = null;
  /** The language packs are looked at in, until one of them is in another. */
  #source = 'en_us';
  #facts = new SvelteMap<string, JobFacts>();
  /** What was written into the game or a map's copy, by job, the newest first. */
  #placed = new SvelteMap<string, string[]>();
  #finished = new SvelteMap<string, Finished>();
  /** Leftovers that are translated again, and what that came to, by job. */
  #retries = new SvelteMap<string, Omit<DoneView['retry'], 'cost'>>();

  /** The app tells what happens from here on; how far a job was before is this window's own to remember. */
  #kept: Record<string, KeptProgress> = {};

  constructor(readonly wb: WorkbenchState) {
    try { this.#kept = JSON.parse(readPreference(progressKey) ?? '{}'); } catch { /* Counted anew. */ }
    for (const [id, kept] of Object.entries(this.#kept)) this.#progress.set(id, new JobProgress(kept));
    wb.listeners.add(event => this.#hear(event));
    // A pack the chat opened and checked is the open pack here too.
    wb.onChecked = scan => this.#checked(scan);
    wb.onModels = () => { void this.#recount(); };
  }

  /** The window is connected: look at what is there. */
  ready(): void {
    if (this.wb.setup) this.step = 'connect';
    if (this.wb.takesDrops) this.wb.client.call('watch_drops', {}, event => this.#dropped(event)).catch(() => {});
    void this.findAi();
    void this.#lookAtSite();
  }

  get runsWithoutWindow(): boolean { return this.wb.runsWithoutWindow; }
  get takesDrops(): boolean { return this.wb.takesDrops; }
  get dropping(): 'over' | 'opening' | null { return this.#opening === 'drop' ? 'opening' : this.#over ? 'over' : null; }
  get #mapOpenForDrop(): boolean {
    return Boolean(
      (this.step === 'start' && this.#look?.pack.map)
      || (this.step === 'check' && this.#look?.pack.map && this.#look.view.state !== 'checking')
    );
  }
  #dropped(event: DropEvent): void {
    // Without an AI there is nothing to do with it yet, and a pack that is being looked at comes first.
    const mapOpen = this.#mapOpenForDrop;
    const free = this.step !== 'connect' && (this.step !== 'check' || mapOpen) && !this.#opening && !this.#mapPackBusy;
    this.#over = event.event === 'over' && free;
    if (event.event !== 'dropped' || !free) return;
    const { token } = event;
    this.calls++;
    if (mapOpen) {
      void this.#dropOnMap(token);
      return;
    }
    void this.#openDropped(token);
  }
  async #openDropped(token: string): Promise<void> {
    await this.#pick('drop', () => this.wb.client.call('open_dropped', { token }));
    // Only the first screen says what is wrong with it.
    if (this.#problem) this.step = 'packs';
  }
  async #dropOnMap(token: string): Promise<void> {
    this.#opening = 'drop';
    this.#problem = null;
    let picked: MapResourcePack | null;
    try {
      picked = await this.wb.client.call('choose_dropped_map_pack', { token });
    } catch (error) {
      this.#opening = null;
      this.#setMapPackProblem(error);
      return;
    }
    this.#opening = null;
    if (!picked) {
      await this.#openDropped(token);
      return;
    }
    this.#mapPackBusy = true;
    try { await this.#rescanMapPack(); }
    catch (error) { this.#setMapPackProblem(error); }
    finally { this.#mapPackBusy = false; }
  }
  #setMapPackProblem(error: unknown): void {
    const problem = problemOf(error);
    this.#problem = problem;
    if (this.step === 'check' && this.#look?.view.state === 'nothing') {
      this.#show({ ...this.#look.view, problem });
    }
  }

  // --- the AI ---

  get #using(): string | null {
    const settings = this.wb.settings;
    return settings?.translate_model.split('/', 1)[0] || settings?.ai || null;
  }
  get connect(): ConnectView {
    return { found: this.#found, using: this.#using, signIn: this.#signIn, trying: this.#trying };
  }
  async findAi(): Promise<void> {
    try { this.#found = await this.wb.client.call('ai_connections', {}); }
    catch (error) { this.#found ??= []; this.#problem = problemOf(error); }
  }
  async useAi(provider: string): Promise<void> {
    this.cancelSignIn();
    try {
      const repriced = this.wb.took(await this.wb.client.call('use_ai', { provider }));
      this.wb.setup = false;
      const job = this.wb.jobs.find(job => job.id === this.#wantsAi);
      if (job && this.step === 'connect') {
        this.openJob(job.id);
        await this.#askOthers(job);
        // What somebody gets a bill for shows its price first.
        if (this.work?.others.some(other => other.ai.provider === provider && ['free', 'plan'].includes(other.cost.payer.kind))) await this.resumeWith(provider);
        return;
      }
      if (this.step === 'connect') this.step = this.#look?.scan ? 'start' : 'packs';
      if (!repriced) await this.#recount();
    } catch (error) {
      this.#trying = { provider, how: 'pick', problem: problemOf(error) };
      void this.findAi();
    }
  }
  async signIn(provider: string, how: 'browser' | 'code' = 'browser'): Promise<void> {
    if (await this.#signInto(provider, how)) await this.useAi(provider);
  }
  /** Whether it went through. */
  async #signInto(provider: string, how: 'browser' | 'code' = 'browser'): Promise<boolean> {
    const before = this.#attempt;
    const attempt = this.#attempt = { id: crypto.randomUUID(), provider };
    const mine = () => this.#attempt === attempt;
    const { client } = this.wb;
    this.#trying = null;
    this.#signIn = { provider, step: 'opening' };
    // The app signs in one way at a time: another one starts once the first is off.
    if (before) await this.#callOff(before);
    if (!mine()) return false;
    try {
      const attemptId = attempt.id;
      const tell = (step: CodexStep) => { if (mine()) this.#signIn = { provider, ...step }; };
      const state = provider === 'openai-codex' ? (await client.call('codex_login', { attemptId, device: how === 'code' }, tell)).state
        : provider === 'claude-code' ? (await client.call('claude_login', { attemptId }, tell)).state
          : await client.call('chatgpt_login', { attemptId, profile: null, newAccount: false });
      if (!mine()) return false;
      this.#attempt = null;
      if (state !== 'connected' && state !== 'ready') {
        this.#signIn = state === 'signed_out' ? { provider, step: 'cancelled' } : { provider, step: 'failed', cause: null, detail: state };
        return false;
      }
      this.#signIn = null;
      await this.findAi();
      return true;
    } catch (error) {
      if (!mine()) return false;
      this.#attempt = null;
      const cause = signInCause(error);
      this.#signIn = cause === 'cancelled' ? { provider, step: 'cancelled' }
        : { provider, step: 'failed', cause, detail: errorText(error) };
      return false;
    }
  }
  async #callOff({ id: attemptId, provider }: { id: string; provider: string }): Promise<void> {
    const command = provider === 'openai-codex' ? 'codex_cancel' : provider === 'claude-code' ? 'claude_cancel' : 'chatgpt_cancel';
    try { await this.wb.client.call(command, { attemptId }); } catch { /* It ended by itself. */ }
  }
  cancelSignIn(): void {
    const attempt = this.#attempt;
    this.#attempt = null;
    this.#signIn = null;
    this.#trying = null;
    if (attempt) void this.#callOff(attempt);
  }
  async openPage(page: 'code' | 'claude'): Promise<void> {
    try { await this.wb.client.call('open_provider_page', { page: page === 'code' ? 'codex_device' : 'claude_code_install' }); }
    catch (error) { this.wb.notify('providerPageError', error); }
  }
  async saveKey(provider: string, key: string, url?: string): Promise<void> {
    this.cancelSignIn();
    this.#trying = { provider, how: 'key', problem: null };
    const refused = (problem: Problem) => { this.#trying = { provider, how: 'key', problem }; };
    try {
      if (url !== undefined) this.wb.took(await this.wb.client.call('set_custom_server', { url, key: key || null }));
      else await this.wb.client.call('set_provider_key', { provider, key });
      await this.findAi();
      const row = this.#found?.find(row => row.provider === provider);
      if (!row?.models) { refused({ code: 'ai-unknown', detail: row?.detail ?? '' }); return; }
      await this.useAi(provider);
    } catch (error) { refused(problemOf(error)); }
  }
  later(): void {
    this.cancelSignIn();
    this.wb.dismissSetup();
    this.go('packs');
  }

  /** Who pays when `provider` answers. */
  #payer(provider: string, row = this.#found?.find(row => row.provider === provider)): Payer {
    if (row?.kind === 'local' || isLocalModel(`${provider}/`)) return { kind: 'free', provider, account: null };
    if (row?.kind === 'plan' || (!row && isAccount(`${provider}/`))) return { kind: 'plan', provider, account: row?.account ?? null };
    return { kind: provider === 'claude-code' && row ? 'organization' : 'key', provider, account: row?.account ?? null };
  }
  #cost(quote: Quote | null, model: string, ai?: AiConnection): Cost {
    const payer = this.#payer(model.split('/', 1)[0] ?? '', ai);
    const left = quote?.cap_usd == null ? null : quote.cap_usd - quote.spent_usd;
    const expected = quote?.expected_usd ?? null;
    return {
      payer: quote?.pays === 'nothing' ? { ...payer, kind: 'free' } : payer,
      usd: expected === null ? null : [Math.min(expected * 0.8, left ?? Infinity), Math.min(expected * 1.3, left ?? Infinity)],
      capUsd: quote?.cap_usd ?? null, share: null, unpriced: quote?.unpriced ?? null,
    };
  }

  // --- jobs ---

  #packOf(job: Job): PackFacts {
    const { instance } = job;
    return {
      name: job.display_name ?? instance?.name ?? basename(job.modpack), icon: instance?.icon ?? null, version: instance?.version ?? null,
      minecraft: instance?.minecraft_version ?? null, loader: instance?.loader ?? null,
      launcher: this.wb.launchers?.instances.find(pack => pack.path === job.modpack)?.launcher ?? null,
      path: job.modpack, map: job.is_map ?? false, zip: instance?.zip ? { missingMods: instance.zip.missing_mods } : null,
    };
  }
  #stages(job: Job, incoming?: import('./ipc').JobEvent): StageId[] {
    const heard = this.#progress.get(job.id);
    const hasPictures = !job.again && (
      heard?.counts.pictures !== undefined
      || heard?.at === 'pictures'
      || (incoming?.event === 'stage' && incoming.stage === 'pictures')
      || (incoming?.event === 'batch_started' && incoming.stage === 'pictures')
    );
    const stages: StageId[] = job.again ? [] : [...(hasPictures ? ['pictures' as const] : []), 'brief', 'terms', 'translate'];
    if (job.crew.depth !== 'off') stages.push('review', 'redo');
    if (job.apply && !job.is_example) stages.push('place');
    if (job.auto_publish && !job.is_example) stages.push('share');
    return stages;
  }
  #stageViews(job: Job): StageView[] {
    const heard = this.#progress.get(job.id);
    const stages = this.#stages(job);
    if (job.now.state !== 'done') return heard?.views(stages) ?? stages.map(id => ({ id, state: 'todo', done: 0, total: 0 }));
    return (heard ?? new JobProgress()).views(stages, true).map(view => view.id === 'place' ? { ...view, state: 'doing' }
      : view.id === 'share' ? { ...view, state: job.after?.share.state === 'done' ? 'done' : 'todo' } : view);
  }
  #status(job: Job): JobStatus {
    if (job.now.state !== 'done') return job.now.state;
    const { after } = job;
    const busy = [after?.files, after?.place, after?.share].some(step => step?.state === 'doing' || (step?.state === 'waiting' && !step.hold));
    return busy ? 'finishing' : 'done';
  }
  #card(job: Job): JobCard {
    const heard = this.#progress.get(job.id);
    const status = this.#status(job);
    const { now, quality } = job;
    const over = status === 'done';
    const lines = heard?.counts.translate ?? (quality ? { done: quality.rows - quality.kept_source, total: quality.rows } : null);
    // Putting it into the game and sharing are what is left at the end.
    const progress = over ? 1 : status === 'finishing' ? Math.max(heard?.progress ?? 0, 0.97) : heard?.progress ?? null;
    const hold = status === 'done'
      ? (job.after?.place.state === 'waiting' ? job.after.place.hold
        : job.after?.share.state === 'waiting' ? job.after.share.hold : null)
      : null;
    const way: MapWay | null = job.is_map ? (job.after?.copy?.way ?? mapWayOf(job.scope)) : null;
    return {
      id: job.id, pack: this.#packOf(job), target: job.target, status, progress, lines,
      minutesLeft: status === 'running' ? heard?.minutesLeft ?? null : null,
      resumesAt: now.state === 'waiting' ? now.at_ms : null, need: now.state === 'needs' ? now.what : null,
      waits: now.state === 'waiting' ? now.why : null, hold, unseen: this.#unseen.has(job.id), applied: job.applied, shared: Boolean(job.publication), way, left: quality?.kept_source ?? 0,
      changedAt: job.updated_ms,
    };
  }
  #cards = $derived.by(() => this.wb.jobs.map(job => this.#card(job)));
  get past(): JobCard[] { return this.#cards; }
  #jobAt = $derived.by(() => this.wb.jobs.find(job => job.id === this.#job) ?? null);

  #hear(event: JobsEvent): void {
    if (event.event === 'job') {
      const { job } = event;
      if (this.#stopping?.id === job.id && job.now.state !== 'running') this.#stopping = null;
      // It goes in again from the start.
      if (job.after?.place.state === 'doing') this.#placed.delete(job.id);
      this.#follow(job);
      return;
    }
    if (event.event === 'run') {
      const { id, message } = event;
      let heard = this.#progress.get(id);
      const job = message.event === 'job' ? message.job : this.wb.jobs.find(job => job.id === id);
      // A finished job that has more to do counts from the start.
      if (!heard || (message.event === 'job' && heard.over)) this.#progress.set(id, heard = new JobProgress());
      if (job) heard.hear(message, this.#stages(job, message));
      if (message.event === 'job') this.#follow(message.job);
      const facts = this.#facts.get(id) ?? { brief: null, names: [], decided: 0 };
      if (message.event === 'brief') this.#facts.set(id, { ...facts, brief: message });
      else if (message.event === 'named') {
        const { source, target, before } = message;
        const others = facts.names.filter(name => name.source !== source);
        const known = before !== null || others.length < facts.names.length;
        this.#facts.set(id, { ...facts, names: [{ source, target }, ...others].slice(0, 60), decided: facts.decided + (known ? 0 : 1) });
      }
      const { progress, at, counts } = heard;
      // Once a percent is often enough.
      if (progress !== null && Math.floor(progress * 100) !== Math.floor((this.#kept[id]?.progress ?? -1) * 100)) {
        this.#kept[id] = { progress, at, counts };
        writePreference(progressKey, JSON.stringify(this.#kept));
      }
      return;
    }
    if (event.event === 'open') {
      this.calls++;
      this.openJob(event.id);
      return;
    }
    if (event.event === 'placed') {
      this.#placed.set(event.id, [event.file, ...(this.#placed.get(event.id) ?? []).filter(file => file !== event.file)].slice(0, 40));
      return;
    }
    const job = event.event === 'done' ? event.result.job : event.job;
    this.#progress.get(job.id)?.end(event.event === 'done');
    if (this.#stopping?.id === job.id) this.#stopping = null;
    this.#follow(job);
  }
  /** What a job found out before this window looked at it; the run tells the rest. */
  async #readFacts(id: string): Promise<void> {
    const facts = await this.wb.client.call('job_facts', { id }).catch(() => null);
    if (facts) this.#facts.set(id, facts);
  }
  /** What the brief has for the person; the rest of it is for the models. */
  #brief(id: string): WorkView['brief'] {
    const brief = this.#facts.get(id)?.brief;
    const about = brief?.told ?? '';
    const voices = brief?.voices.flatMap(({ name, tone }) => name ? [{ who: name, how: tone ?? '' }] : []) ?? [];
    return about || voices.length ? { about, voices } : null;
  }
  /** The names that are settled, and the ones the agents ask each other about right now. */
  #terms(id: string): LiveTerm[] {
    const asked = this.#progress.get(id)?.terms ?? [];
    const names = new Map(asked.map(term => [term.source.toLocaleLowerCase(), term]));
    for (const { source, target } of this.#facts.get(id)?.names ?? []) {
      const key = source.toLocaleLowerCase();
      if (!names.get(key)?.target) names.set(key, { source, target, rows: names.get(key)?.rows ?? 0 });
    }
    return [...names.values()];
  }
  /** Translated, and on its way to where it is used. What is only shared still is done for the person: they can play. */
  #placing(job: Job): boolean {
    return job.now.state === 'done' && [job.after?.files, job.after?.place].some(step => step?.state === 'doing' || (step?.state === 'waiting' && !step.hold));
  }
  #finishing({ id, after, publication }: Job): WorkView['finishing'] {
    return {
      place: follow(after?.place), share: { ...follow(after?.share), url: publication?.url ?? null }, copy: after?.copy ?? null,
      files: this.#placed.get(id) ?? [],
    };
  }
  /** What the open screen makes of a job that changed. */
  #follow(job: Job): void {
    const looked = this.#job === job.id && (this.step === 'work' || this.step === 'done');
    if (job.now.state === 'done' && delete this.#kept[job.id]) writePreference(progressKey, JSON.stringify(this.#kept));
    if (job.now.state === 'done') {
      if (looked) { if (this.step === 'work' && !this.#placing(job)) this.step = 'done'; void this.#readFinished(job.id); }
      else if (job.after?.files.state === 'done' && !this.#finished.has(job.id) && Date.now() - job.updated_ms < 60_000) this.#unseen.add(job.id);
    } else if (looked) this.step = 'work';
    if (['running', 'queued', 'done'].includes(job.now.state)) {
      this.#rest.delete(job.id);
      this.#others.delete(job.id);
      return;
    }
    if (job.now.state === 'needs') void this.#askPrice(job);
    if (looked && !this.#others.has(job.id)) void this.#askOthers(job);
  }
  async #askPrice(job: Job): Promise<void> {
    if (job.now.state !== 'needs' || fixes[job.now.what] !== 'see_price') return;
    // Pressing the button asks once more, and says why there is none.
    await this.#price(job.id).catch(() => {});
  }
  async #price(id: string): Promise<void> {
    this.#rest.delete(id);
    this.#rest.set(id, await this.wb.client.call('job_quote', { id, scope: null, review: false }));
  }
  /** Who else could go on with a job that stands still. */
  async #askOthers(job: Job): Promise<void> {
    if (job.is_mock || job.taken || ['running', 'queued', 'done'].includes(job.now.state)) return;
    const others = await this.wb.client.call('job_ais', { id: job.id }).catch(() => []);
    const still = this.wb.jobs.find(other => other.id === job.id);
    if (still && !['running', 'queued', 'done'].includes(still.now.state)) this.#others.set(job.id, others);
  }

  // --- what to translate ---

  get packs(): PacksView {
    const { launchers, launcherBusy } = this.wb;
    const cards = this.#cards;
    const target = this.wb.pair.target;
    const rows = (launchers?.instances ?? []).map((pack): PackRow => {
      const jobs = this.wb.jobs.filter(job => job.modpack === pack.path && job.target === target);
      const finished = jobs.find(job => job.state === 'completed');
      // One that was given up counts while nothing else was translated.
      const open = jobs.find(job => !['done', 'stopped'].includes(job.now.state)) ?? (finished ? undefined : jobs[0]);
      const shared = this.#shared.get(pack.id) ?? null;
      const moved = finished?.instance?.version && pack.version && finished.instance.version !== pack.version;
      return {
        name: pack.name, icon: pack.icon, version: pack.version, minecraft: pack.minecraft_version, loader: pack.loader, launcher: pack.launcher,
        path: pack.path, map: false, id: pack.id, playedAt: pack.played_ms ?? null,
        state: open ? 'open' : finished ? moved ? 'updated' : 'translated' : shared?.exact ? 'shared' : 'new',
        applied: jobs.some(job => job.applied), shared, job: cards.find(card => card.id === (open ?? finished)?.id) ?? null,
      };
    });
    return {
      loading: launcherBusy && !launchers,
      pinned: cards.filter(card => card.unseen || !['done', 'stopped'].includes(card.status)),
      packs: rows.toSorted((a, b) => (b.playedAt ?? 0) - (a.playedAt ?? 0)),
      launchers: (launchers?.roots ?? []).map(root => ({
        launcher: root.launcher, path: root.path, custom: root.custom, packs: rows.filter(row => row.launcher === root.launcher).length,
        problem: root.problem ? problemOf(root.problem) : null,
      })),
      opening: this.#opening, problem: this.#problem,
    };
  }
  async #lookAtSite(): Promise<void> {
    await this.wb.client.call('shared_packs', { target: this.wb.pair.target }, ({ id, shared }) => this.#shared.set(id, shared)).catch(() => {});
  }
  async findPacks(): Promise<void> {
    await this.wb.loadLaunchers();
    await this.#lookAtSite();
  }
  setLauncherFolder(launcher: LauncherId, reset: boolean): Promise<void> { return this.wb.setLauncherRoot(launcher, reset); }
  pickPack(id: string): Promise<void> {
    return this.#pick(id, () => this.wb.client.call('select_launcher_instance', { id }));
  }
  pickFolder(): Promise<void> { return this.#pick('folder', () => this.wb.client.call('choose_folder', {})); }
  pickMap(zip: boolean): Promise<void> { return this.#pick('map', () => this.wb.client.call('choose_map', { zip })); }
  async #pick(id: string, choose: () => Promise<string | null>): Promise<void> {
    if (this.#opening) return;
    this.#opening = id;
    this.#problem = null;
    let pack: PackFacts;
    try {
      const folder = await choose();
      if (!folder) return;
      const instance = await this.wb.client.call('selected_instance', {});
      this.wb.selected(folder, instance);
      pack = this.#factsOf(folder, instance);
    } catch (error) { this.#problem = problemOf(error); return; }
    finally { this.#opening = null; }
    // The last pack may have been in another language.
    this.wb.source = this.#source;
    await this.#check(pack);
  }
  #factsOf(path: string, instance: InstanceMetadata | null): PackFacts {
    return {
      name: instance?.name ?? basename(path), icon: instance?.icon ?? null, version: instance?.version ?? null,
      minecraft: instance?.minecraft_version ?? null, loader: instance?.loader ?? null,
      launcher: this.wb.launchers?.instances.find(pack => pack.path === path)?.launcher ?? null, path, map: instance?.map ?? false,
      zip: instance?.zip ? { missingMods: instance.zip.missing_mods } : null,
    };
  }

  // --- looking at it ---

  get check(): CheckView | null { return this.#look && { ...this.#look.view, pack: this.#look.pack, ...this.wb.pair }; }
  #show(view: Looked, over: Partial<Look> = {}): void {
    if (this.#look) this.#look = { ...this.#look, ...over, view };
  }
  /** The language the open pack is in, when that is not the one it was looked for in. */
  async #written(): Promise<string | null> {
    const written = await this.wb.client.call('pack_language', {}).catch(() => null);
    return written === this.wb.target || written === this.wb.source ? null : written;
  }
  async #check(pack: PackFacts): Promise<void> {
    const turn = ++this.#turn;
    const stale = () => turn !== this.#turn;
    const { client } = this.wb;
    this.#look = { pack, scan: null, shared: null, previous: null, keep: null, rest: null, view: { state: 'checking', done: 0, total: null, found: {} } };
    this.step = 'check';
    if (!this.wb.validPair) {
      const written = await this.#written();
      if (stale()) return;
      if (!written) { this.#show({ state: 'languages' }); return; }
      this.wb.source = written;
    }
    const { pair } = this.wb;
    const site = this.wb.settings?.check_existing && this.wb.webOrigin && !this.wb.example;
    const looking = site && !pack.map ? client.call('existing_translation', { folder: pack.path, target: pair.target }).catch(() => null) : Promise.resolve(null);
    try {
      const scan = await client.call('scan_selected', pair, event => {
        if (!stale() && this.#look?.view.state === 'checking') this.#show({ state: 'checking', ...event });
      });
      if (stale()) return;
      const written = scan.entries ? null : await this.#written();
      if (stale()) return;
      if (written) { this.wb.source = written; return await this.#check(pack); }
      const before = this.wb.jobs.find(job => job.modpack === pack.path && job.target === pair.target && job.state === 'completed' &&
        (job.instance?.version ?? null) === pack.version);
      const [shared, map, rest] = await Promise.all([
        looking, site && pack.map && scan.pending ? client.call('shared_map', pair).catch(() => null) : null,
        before && !before.taken ? client.call('job_quote', { id: before.id, scope: null, review: false }).catch(() => null) : null,
      ]);
      if (stale()) return;
      this.wb.scan = scan;
      const look = { scan, shared, rest };
      const lines = scan.pending;
      const hasPictures = (scan.pictures ?? 0) > 0;
      if (before) {
        const fresh = rest?.lines ? { lines: rest.lines, cost: this.#cost(rest, before.crew.translate) } : null;
        this.#show({ state: 'nothing', why: 'translated', lines: scan.entries, files: scan.files, job: this.#card(before), fresh, taken: before.taken !== null, problem: null }, look);
      } else if (!lines && !hasPictures) {
        this.#show({ state: 'nothing', why: scan.existing ? 'existing' : 'empty', lines: scan.existing, files: scan.files, job: null, fresh: null, taken: false, problem: null }, look);
      } else if (shared?.exact) {
        this.#shared.set(this.wb.launchers?.instances.find(found => found.path === pack.path)?.id ?? pack.path, shared);
        this.#show({ state: 'shared', shared, lines, taking: null, problem: null }, look);
      } else if (map) this.#show({ state: 'shared_map', shared: map, taking: false, problem: null }, look);
      else {
        this.#look = { ...this.#look!, ...look };
        this.step = 'start';
      }
      if (this.wb.settings?.translation.reuse_previous && !this.wb.example && !pack.map) void this.#keepEarlier(turn, pack.path);
    } catch (error) {
      if (!stale()) this.#show({ state: 'failed', problem: problemOf(error) });
    }
  }
  /** An older version's translation arrives after the first numbers: the start then says what it keeps. */
  async #keepEarlier(turn: number, folder: string): Promise<void> {
    const kept = await this.wb.client.call('previous_translation', { folder, ...this.wb.pair }).catch(() => null);
    if (kept && turn === this.#turn) this.#count(kept);
  }
  #count({ previous, ways, ...numbers }: ScopePreview): void {
    const look = this.#look;
    if (look?.scan) this.#look = { ...look, previous, scan: { ...look.scan, ...numbers, ...(ways !== undefined ? { ways } : {}) } };
  }
  /** Another AI, or another way to use it, costs something else. */
  async #recount(): Promise<void> {
    const scope = this.#look?.scan?.scope;
    if (!this.#look?.scan) return;
    const run = this.setScope(scope ?? {});
    this.#recounting = run;
    try { await run; } finally { if (this.#recounting === run) this.#recounting = null; }
  }
  #checked(scan: Scan): void {
    const pack = this.#factsOf(scan.folder, this.wb.selectedInstance);
    this.#turn++;
    this.#look = { pack, scan, shared: null, previous: this.wb.previous?.preview ?? null, keep: null, rest: null, view: { state: 'checking', done: 0, total: null, found: {} } };
    if (this.step !== 'work' && this.step !== 'done') this.step = 'start';
  }
  cancelCheck(): void { this.go('packs'); }
  /** Whoever goes elsewhere waits for no check any more. */
  #leaveCheck(): void {
    if (this.step !== 'check' || this.#look?.view.state !== 'checking') return;
    this.#turn++;
    this.#look = null;
    this.wb.client.call('cancel_scan', {}).catch(() => {});
  }
  async checkAgain(): Promise<void> { if (this.#look) await this.#check(this.#look.pack); }
  translateAnyway(): void {
    if (!this.#look?.scan) return;
    this.#look = { ...this.#look, keep: null };
    this.step = 'start';
  }
  async translateRest(): Promise<void> {
    const look = this.#look;
    if (look?.view.state !== 'shared_map') return;
    this.#look = { ...look, keep: look.view.shared.id };
    this.step = 'start';
    await this.#recount();
  }
  async translateFresh(): Promise<void> {
    const look = this.#look;
    if (look?.view.state !== 'nothing' || !look.view.job || !look.rest) return;
    const { view, rest } = look;
    const { id } = look.view.job;
    try {
      this.wb.keep(await this.wb.client.call('resume_job', { id, order: { capUsd: rest.cap_usd, unpriced: rest.unpriced !== null } }));
      this.openJob(id);
    } catch (error) { this.#show({ ...view, problem: problemOf(error) }); }
  }
  async takeShared(): Promise<void> {
    const look = this.#look;
    if (look?.view.state === 'shared_map') {
      const { view } = look;
      const { id, url } = view.shared;
      this.#show({ ...view, taking: true, problem: null });
      try {
        const job = await this.wb.client.call('take_map', { id, url, ...this.wb.pair });
        this.wb.keep(job);
        this.openJob(job.id);
      } catch (error) { this.#show({ ...view, taking: false, problem: problemOf(error) }); }
      return;
    }
    if (look?.view.state !== 'shared') return;
    const { view } = look;
    const { shared } = view;
    // A translation from before moru kept its lines can only be downloaded on its page.
    if (!shared.lock) { await this.wb.client.call('open_existing', { packId: shared.pack_id, url: shared.url }).catch(error => this.#show({ ...view, problem: problemOf(error) })); return; }
    this.#show({ ...view, taking: 'downloading', problem: null });
    try {
      const job = await this.wb.client.call('take_existing', { packId: shared.pack_id, ...this.wb.pair }, ({ step }) => {
        if (step === 'applying') this.#show({ ...view, taking: 'applying', problem: null });
      });
      this.wb.keep(job);
      this.openJob(job.id);
    } catch (error) { this.#show({ ...view, taking: null, problem: problemOf(error) }); }
  }

  // --- the start ---

  #offers = $derived.by<Offer[] | null>(() => {
    const scan = this.#look?.scan;
    return scan ? scan.offers.map(({ preset, quote, slow, translate, terms, review, merge, pictures, better_reader }) => ({
      preset, minutes: quote.minutes, cost: this.#cost(quote, translate),
      models: { translate, terms, review, merge, ...(pictures ? { pictures } : {}) },
      slow: slow && { minutes: slow.minutes, cost: this.#cost(slow, translate) },
      ...(quote.sees === false ? { blind: true } : {}),
      ...(better_reader ? { betterReader: better_reader } : {}),
    })) : null;
  });
  #chosen = $derived.by<Preset>(() => {
    const wanted = this.wb.settings?.preset ?? 'balanced';
    return usualPreset(this.#offers?.map(offer => offer.preset) ?? [], wanted) ?? wanted;
  });
  get start(): StartView | null {
    const look = this.#look;
    const scan = look?.scan;
    const settings = this.wb.settings;
    if (!look || !scan || !settings) return null;
    const scope = scan.scope ?? {};
    const offer = this.#offers?.find(offer => offer.preset === this.#chosen);
    const slow = this.#on('slow');
    const cost = slow && offer?.slow ? offer.slow.cost : offer?.cost;
    const kept = look.previous?.reused ?? 0;
    const lines = scan.pending - kept;
    const files = new Map<TextKind, number>();
    for (const unit of scan.units ?? []) for (const file of unit.files) {
      if (!leavesOut(scope, unit, file)) files.set(file.kind, (files.get(file.kind) ?? 0) + 1);
    }
    const first = this.#cards.find(card => card.status === 'running' || card.status === 'queued') ?? null;
    const pictures = scan.pictures ?? 0;
    const picturesIncluded = pictures > 0 && !picturesLeftOut(scope) && !(scan.map && scope.way === 'pack');
    return {
      pack: look.pack, source: scan.source, target: scan.target, lines, kept, keptFrom: look.previous?.sources ?? [], remembered: scan.offers?.[0]?.quote.remembered ?? 0, existing: scan.existing,
      kinds: kindRows(scan.units ?? [], scope).filter(row => files.has(row.kind)).map(({ kind, lines }) => ({ kind, files: files.get(kind) ?? 0, lines })),
      unreadable: [...new Set([...scan.unsupported, ...scan.map?.unreadable.files ?? []])], map: scan.map ?? null, ways: scan.ways ?? [], mapPackBusy: this.#mapPackBusy, pictures, units: scan.units ?? [], scope,
      leftOut: { ...(scan.left_out ?? { files: 0, lines: 0 }), mods: scope.mods?.length ?? 0 },
      offers: this.#offers, chosen: this.#chosen, slow: slow && Boolean(offer?.slow),
      apply: look.pack.zip ? null : look.pack.map || this.#on('apply'),
      share: this.wb.example || !this.wb.webOrigin || look.pack.zip?.missingMods ? null : this.#on('share'),
      speech: settings.translation.speech_level, terms: settings.translation.term_style,
      blocked: !this.#offers?.length ? 'no_ai' : this.#counting || this.#mapPackBusy ? 'counting' : !scan.pending && !picturesIncluded ? 'nothing' : this.#beginning ? 'starting'
        : cost?.unpriced && settings.translation.budget_usd !== null ? 'limit_unpriced' : null,
      limitUsd: settings.translation.budget_usd, behind: first, problem: this.#problem,
    };
  }
  setLanguages(source: string, target: string): void {
    const { pair } = this.wb;
    // Picked for both, a language is the one that was picked last, and the other takes the place it had.
    if (source === target) { if (target === pair.target) target = pair.source; else source = pair.target; }
    this.#source = this.wb.source = source;
    this.wb.target = target;
    if (source !== target) void this.wb.saveSettingsPatch({ target });
    this.#shared.clear();
    void this.#lookAtSite();
    if (this.#look) void this.checkAgain();
  }
  choose(preset: Preset): void { void this.wb.saveSettingsPatch({ preset }); }
  #usual(what: Switch): boolean {
    const { settings } = this.wb;
    if (what === 'slow') return settings?.translation.slow ?? false;
    return (what === 'apply' ? settings?.auto_apply : settings?.auto_upload) ?? true;
  }
  #on(what: Switch): boolean {
    const usual = this.#usual(what);
    const switched = this.#switched[what];
    return switched?.usual === usual ? switched.on : usual;
  }
  #switch(what: Switch, on: boolean): void { this.#switched = { ...this.#switched, [what]: { on, usual: this.#usual(what) } }; }
  setSlow(on: boolean): void { this.#switch('slow', on); }
  setApply(on: boolean): void { this.#switch('apply', on); }
  setShare(on: boolean): void { this.#switch('share', on); }
  async setScope(scope: Scope): Promise<void> {
    const look = this.#look;
    if (!look?.scan) return;
    const turn = this.#turn;
    this.#problem = null;
    this.#look = { ...look, scan: { ...look.scan, scope } };
    this.#counting = true;
    try {
      const numbers = await this.wb.client.call('scope_preview', { ...this.wb.pair, scope, shared: look.keep });
      if (turn === this.#turn) this.#count(numbers);
    } catch (error) { this.#look = look; this.#problem = problemOf(error); }
    finally { this.#counting = false; }
  }
  async chooseMapPack(zip: boolean): Promise<void> {
    if (!this.#look?.pack.map || this.#mapPackBusy) return;
    this.#problem = null;
    this.#mapPackBusy = true;
    try {
      const picked = await this.wb.client.call('choose_map_pack', { zip });
      if (!picked) return;
      await this.#rescanMapPack();
    } catch (error) { this.#setMapPackProblem(error); }
    finally { this.#mapPackBusy = false; }
  }
  async clearMapPack(): Promise<void> {
    if (!this.#look?.pack.map || this.#mapPackBusy) return;
    this.#problem = null;
    this.#mapPackBusy = true;
    try {
      await this.wb.client.call('clear_map_pack', {});
      await this.#rescanMapPack();
    } catch (error) { this.#setMapPackProblem(error); }
    finally { this.#mapPackBusy = false; }
  }
  async #rescanMapPack(): Promise<void> {
    const look = this.#look;
    if (!look) return;
    if (this.step === 'check') { await this.#check(look.pack); return; }
    const turn = ++this.#turn;
    const scan = await this.wb.client.call('scan_selected', this.wb.pair);
    if (turn !== this.#turn || !this.#look) return;
    this.wb.scan = scan;
    this.#look = { ...this.#look, scan };
  }
  async setPicturesModel(model: string): Promise<void> {
    this.#problem = null;
    try {
      await this.wb.saveSettingsPatch({ pictures_model: model });
      if (this.#recounting) await this.#recounting;
    } catch (error) {
      this.#problem = problemOf(error);
    }
  }
  async setTone(speech: SpeechLevel, terms: TermStyle): Promise<void> {
    await this.wb.saveSettingsPatch({ translation: { speech_level: speech, term_style: terms } });
  }
  async begin(): Promise<void> {
    const start = this.start;
    const offer = start?.offers?.find(offer => offer.preset === start.chosen);
    if (!start || !offer || start.blocked) return;
    const { cost } = start.slow && offer.slow ? offer.slow : offer;
    const order: Order = {
      preset: start.chosen, ...(start.apply === null ? {} : { apply: start.apply }), slow: start.slow, scope: start.scope, capUsd: cost.capUsd, unpriced: cost.unpriced !== null,
      ...(start.share === null ? {} : { share: start.share }), ...(this.#look?.keep ? { keep: this.#look.keep } : {}),
    };
    this.#beginning = true;
    this.#problem = null;
    try {
      this.openJob((await this.wb.runTranslation(null, order)).id);
    } catch (error) { this.#problem = problemOf(error); }
    finally { this.#beginning = false; }
  }

  // --- working ---

  go(step: 'packs' | 'connect'): void {
    this.#leaveCheck();
    this.cancelSignIn();
    this.#problem = null;
    this.#wantsAi = null;
    this.step = step;
    if (step === 'connect') void this.findAi();
  }
  openJob(id: string): void {
    const job = this.wb.jobs.find(job => job.id === id);
    if (!job) return;
    this.#leaveCheck();
    if (this.#job !== id) this.cancelSignIn();
    this.#job = id;
    this.#problem = null;
    this.#unseen.delete(id);
    this.wb.showJob(id);
    this.step = job.now.state === 'done' && !this.#placing(job) ? 'done' : 'work';
    if (job.now.state === 'done') { void this.#readFinished(id); return; }
    void this.#askPrice(job);
    void this.#askOthers(job);
    void this.#readFacts(id);
  }
  get work(): WorkView | null {
    const job = this.#jobAt;
    if (!job || (job.now.state === 'done' && !this.#placing(job))) return null;
    const over = job.now.state === 'done';
    const heard = this.#progress.get(job.id);
    const { now } = job;
    const rest = this.#rest.get(job.id);
    const running = now.state === 'running';
    const model = job.crew.translate;
    const busy = new Set([...(heard?.open.values() ?? [])].map(({ file }) => file));
    return {
      job: this.#card(job), starting: running && (heard?.starting ?? true), stopping: this.#stopping?.id === job.id ? this.#stopping.how : null,
      stages: this.#stageViews(job),
      at: over ? 'place' : running ? heard?.at ?? null : null, crew: heard?.crew ?? { pictures: 0, terms: 0, translate: 0, review: 0, redo: 0 },
      atOnce: job.max_concurrent, slowed: heard?.slowed ?? null, linesPerMinute: running ? heard?.linesPerMinute ?? null : null,
      files: [...busy].flatMap(path => { const file = heard?.files.get(path); return file ? [{ path, ...file }] : []; }),
      live: heard?.live ?? [], fixes: heard?.fixes ?? 0,
      brief: this.#brief(job.id), terms: this.#terms(job.id), decided: this.#facts.get(job.id)?.decided ?? 0,
      reading: heard?.reading ?? [], phase: heard?.phase ?? null, finishing: over ? this.#finishing(job) : null,
      cost: { ...this.#cost(null, model), capUsd: job.budget?.cap_usd ?? null, spentUsd: Math.max(job.usage.cost, heard?.usd ?? 0) },
      switched: heard?.switched ?? {},
      waiting: now.state === 'waiting' ? { why: now.why, at: now.at_ms, sure: now.sure, problem: now.error ? problemOf(now.error) : null } : null,
      pausedBy: now.state === 'paused' && now.why && now.why !== 'user' ? 'limit' : null, goesOn: job.goes_on,
      need: now.state === 'needs' ? { what: now.what, fix: fixes[now.what], problem: now.error ? problemOf(now.error) : null } : null,
      rest: rest ? { lines: rest.lines, cost: this.#cost(rest, model) } : null,
      others: (this.#others.get(job.id) ?? []).map(({ crew, quote, ...ai }): OtherAi => ({
        ai, cost: this.#cost(quote, crew.translate, ai), minutes: quote.minutes,
      })).toSorted((a, b) => Number(a.cost.payer.kind === 'key' || a.cost.payer.kind === 'organization') -
        Number(b.cost.payer.kind === 'key' || b.cost.payer.kind === 'organization')),
      signIn: this.#signIn?.provider === model.split('/', 1)[0] ? this.#signIn : null, problem: this.#problem,
    };
  }
  async #tell(job: Job, act: () => Promise<unknown>): Promise<void> {
    this.#problem = null;
    try { await act(); }
    catch (error) {
      if (this.#stopping?.id === job.id) this.#stopping = null;
      // Its own screen says it, and the notice does once another one is open.
      if (this.#job === job.id) this.#problem = problemOf(error); else this.wb.notify('error', error);
    }
  }
  async #stop(how: 'pause' | 'cancel'): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    this.#stopping = { id: job.id, how };
    await this.#tell(job, () => this.wb.client.call(how === 'pause' ? 'pause_job' : 'cancel_job', { id: job.id }));
  }
  pause(): Promise<void> { return this.#stop('pause'); }
  cancel(): Promise<void> { return this.#stop('cancel'); }
  async #goOn(job: Job, order: Order): Promise<void> {
    await this.#tell(job, async () => {
      const going = await this.wb.client.call('resume_job', { id: job.id, order });
      this.wb.keep(going);
      this.#follow(going);
    });
  }
  async resume(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    const seen = this.#rest.get(job.id);
    await this.#goOn(job, seen ? { capUsd: seen.cap_usd, unpriced: seen.unpriced !== null } : {});
    // A price nobody showed yet: it shows now, by the button that goes on.
    if (this.#problem?.code === 'price-unseen') await this.#tell(job, () => this.#price(job.id));
  }
  async setGoesOn(on: boolean): Promise<void> { if (this.#job) await this.wb.setAutoResume(this.#job, on); }
  async setAtOnce(requests: number): Promise<void> {
    const run = this.wb.live;
    if (run && this.wb.liveId === this.#job) await run.setCeiling(this.wb.client, requests);
  }
  async fix(): Promise<void> {
    const job = this.#jobAt;
    if (job?.now.state !== 'needs') return;
    const provider = job.crew.translate.split('/', 1)[0] ?? '';
    switch (fixes[job.now.what]) {
      // Signed in again, it goes on by itself, with the models the person chose.
      case 'sign_in': if (isAccount(`${provider}/`)) await this.#signInto(provider); else this.#chooseAi(job); break;
      case 'top_up': await this.wb.openBilling(job.crew.translate); break;
      case 'choose_ai': this.#chooseAi(job); break;
      case 'other_pack': this.go('packs'); break;
      case 'find_folder':
      case 'find_pack':
        await this.findFolder(); break;
      default: await this.resume();
    }
  }
  /** The screen comes back to the job once there is an AI. */
  #chooseAi(job: Job): void {
    this.go('connect');
    this.#wantsAi = job.id;
  }
  async resumeWith(provider: string): Promise<void> {
    const job = this.#jobAt;
    const quote = job && this.#others.get(job.id)?.find(ai => ai.provider === provider)?.quote;
    if (job && quote) await this.#goOn(job, { ai: provider, capUsd: quote.cap_usd, unpriced: quote.unpriced !== null });
  }

  // --- done ---

  async #readFinished(id: string): Promise<void> {
    const { client } = this.wb;
    const job = this.wb.jobs.find(job => job.id === id);
    // What still goes somewhere comes first.
    if (!job || this.#status(job) !== 'done') return;
    const known = <T>(asked: Promise<T>) => asked.catch(() => null);
    const priced = (asked: Promise<Quote>): Promise<Priced> =>
      asked.then(quote => ({ quote, problem: null }), error => ({ quote: null, problem: problemOf(error) }));
    const [play, state] = await Promise.all([known(client.call('play_options', { id })), known(client.call('apply_state', { id }))]);
    const left = await known(this.wb.serial(id, () => client.call('review_rows', { id, filter: 'failed' }))) ?? [];
    const pack = this.#packOf(job);
    const isPackOnlyMap = Boolean(job.is_map && (job.after?.copy?.way === 'pack' || job.scope?.way === 'pack') && !job.taken && !job.is_mock);
    const copyScope = isPackOnlyMap ? pickWay(job.scope ?? {}, 'copy') : null;
    const [review, retry, samples, saved, jobScope, expandQuote, pictures] = await Promise.all([
      this.#unread(job) ? priced(client.call('job_quote', { id, scope: null, review: !this.#readsRest(job) })) : null,
      left.length && !job.taken ? priced(client.call('retranslate_quote', { id, rows: left.map(row => row.id) })) : null,
      known(client.call('job_samples', { id })),
      pack.zip && !pack.map ? known(client.call('export_manifest', { id })) : null,
      isPackOnlyMap ? known(this.wb.serial(id, () => client.call('job_scope', { id }))) : null,
      copyScope ? priced(client.call('job_quote', { id, scope: copyScope, review: false })) : null,
      job.pictures_unread && !job.taken && !job.is_mock ? priced(client.call('job_quote', { id, scope: null, review: false })) : null,
    ]);
    const packStays = jobScope?.ways?.find(item => item.way === 'pack')?.stays ?? {};
    const expandMap = expandQuote && (expandQuote.problem !== null || expandQuote.quote.lines > 0)
      ? { quote: expandQuote, stays: packStays } : null;
    let picture: MapPicture | null = this.#finished.get(id)?.picture ?? null;
    if ((job.after?.pictures ?? 0) > 0) {
      const allRows = await known(this.wb.serial(id, () => client.call('review_rows', { id, filter: 'all' }))) ?? [];
      for (const picId of translatedPictureIds(allRows).slice(0, 3)) {
        const preview = await known(this.wb.serial(id, () => client.call('picture', { id, picture: picId })));
        if (preview?.after) { picture = preview; break; }
      }
    }
    const applied = state?.applied;
    const kinds = Object.entries(saved?.kinds ?? {});
    this.#finished.set(id, {
      play, left, review, retry, expandMap, pictures, samples: samples ?? this.#finished.get(id)?.samples ?? [], picture, behind: applied?.behind ?? false,
      applied: applied ? { language: applied.language, resourcePack: applied.resource_pack, manualDatapack: applied.datapack?.place === 'manual' } : null,
      files: ([['resource_pack', 'resourcepacks'], ['overrides', 'pack']] as const)
        .flatMap(([kind, to]) => kinds.filter(([, of]) => of === kind).map(([file]) => ({ name: basename(file), to }))),
    });
  }
  /** Whether its reviewers were kept from reading some of it, and only that is left to read. */
  #readsRest({ crew, quality }: Job): boolean { return crew.depth === 'full' && Boolean(quality?.unread); }
  /** Lines nobody read over, of one that was made here. */
  #unread(job: Job): number {
    const { quality } = job;
    if (job.taken || job.is_mock) return 0;
    if (!quality) return Infinity;
    return job.crew.depth === 'full' ? quality.unread : Math.max(0, quality.rows - quality.kept_source - quality.read);
  }
  get done(): DoneView | null {
    const job = this.#jobAt;
    if (job?.now.state !== 'done' || this.step !== 'done') return null;
    const { quality, after, publication } = job;
    // What only waits for its turn is on its way.
    const going = (step?: StepView): FollowUp => {
      const now = follow(step);
      return now.state === 'waiting' && !now.hold ? { ...now, state: 'doing' } : now;
    };
    const read = this.#finished.get(job.id);
    const files = new Map<string, DoneView['left'][number]>();
    for (const row of read?.left ?? []) {
      const { file } = row.id;
      const same = files.get(file);
      files.set(file, same ? { ...same, lines: same.lines + 1 }
        : { file, lines: 1, reason: row.errors[0] ?? '', kind: openReason(row.errors), first: row.id });
    }
    const corrected = Object.values(quality?.corrected ?? {}).reduce((sum, rows) => sum + (rows ?? 0), 0);
    const unread = this.#unread(job);
    const retry = this.#retries.get(job.id) ?? { running: null, fixed: null, problem: null };
    const card = this.#card(job);
    const isPackWay = card.way === 'pack';
    const expandRead = read?.expandMap;
    return {
      job: card, place: going(after?.place), takenOut: job.apply && after?.place.state === 'off',
      share: { ...going(after?.share), url: publication?.url ?? job.taken?.url ?? null, anonymous: publication?.anonymous ?? !this.wb.account },
      applied: read?.applied ?? null, copy: after?.copy ?? null, pictures: after?.pictures ?? 0,
      picturesUnread: read?.pictures && job.pictures_unread ? {
        count: job.pictures_unread, sees: read.pictures.quote?.sees !== false,
        cost: read.pictures.quote ? this.#cost(read.pictures.quote, job.crew.translate) : null, problem: read.pictures.problem,
      } : null,
      packOnly: isPackWay ? null : this.wb.mapPackCoverage(job),
      expandMap: expandRead ? {
        lines: expandRead.quote.quote?.lines ?? Object.values(expandRead.stays).reduce((sum, n) => sum + n, 0),
        stays: expandRead.stays,
        cost: expandRead.quote.quote ? this.#cost(expandRead.quote.quote, job.crew.translate) : null,
        problem: expandRead.quote.problem,
      } : null,
      behind: { place: after?.copy ? after.copy.behind ?? false : read?.behind ?? false, share: publication?.changed ?? false },
      takenFrom: job.taken?.url ?? null, files: read?.files ?? [],
      quality: quality && {
        lines: quality.rows, reviewed: quality.read, corrected, terms: quality.names || null, left: quality.kept_source,
      },
      left: [...files.values()], samples: read?.samples ?? [], picture: read?.picture ?? null, planUse: job.plan_use ?? [],
      older: unread === Infinity, unread: unread === Infinity ? 0 : unread,
      review: unread ? { rest: this.#readsRest(job), cost: read?.review?.quote ? this.#cost(read.review.quote, job.crew.review) : null, problem: read?.review?.problem ?? null } : null,
      retry: {
        ...retry, cost: read?.retry?.quote ? this.#cost(read.retry.quote, job.crew.translate) : null, problem: retry.problem ?? read?.retry?.problem ?? null,
      },
      play: read?.play ?? null, spentUsd: job.usage.cost, payer: this.#payer(job.crew.translate.split('/', 1)[0] ?? ''), problem: this.#problem,
    };
  }
  /** Into the game or to the site, whichever job is open by now. */
  async #take(id: string, step: 'place' | 'share', gameClosed = false): Promise<void> {
    this.wb.keep(await this.wb.client.call('take_step', { id, step, gameClosed }));
  }
  async #takeNow(step: 'place' | 'share', gameClosed = false): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    await this.#tell(job, () => this.#take(job.id, step, gameClosed));
    await this.#readFinished(job.id);
  }
  place(gameClosed = false): Promise<void> { return this.#takeNow('place', gameClosed); }
  share(): Promise<void> { return this.#takeNow('share'); }
  async findFolder(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    await this.#tell(job, async () => {
      const found = await this.wb.client.call('relocate_job', { id: job.id });
      if (!found) return;
      // The app goes on with whatever waited for it.
      this.wb.keep(found);
    });
  }
  async sendFixes(): Promise<void> {
    const behind = this.done?.behind;
    const job = this.#jobAt;
    if (!job || !behind) return;
    await this.#tell(job, async () => {
      if (behind.place) await this.#take(job.id, 'place');
      if (behind.share) await this.#take(job.id, 'share');
    });
    await this.#readFinished(job.id);
  }
  async takeOut(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    // Pressed again under the words that ask for it, it says that the game is closed.
    const gameClosed = this.#problem?.code === 'game-unsure';
    await this.#tell(job, async () => {
      const { status } = await this.wb.client.call('undo_apply', { id: job.id, gameClosed });
      if (status === 'undone') return;
      throw new Error(status === 'running' ? 'game-running: ' : 'game-unsure: ');
    });
    await this.#readFinished(job.id);
  }
  async name(name: string): Promise<void> {
    const job = this.#jobAt;
    if (job) await this.#tell(job, async () => this.wb.keep(await this.wb.client.call('rename_job', { id: job.id, name })));
  }
  async play(): Promise<void> {
    const job = this.#jobAt;
    if (job) await this.#tell(job, () => this.wb.client.call('play', { id: job.id }));
  }
  async openSite(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    await this.#tell(job, () => job.taken ? this.wb.client.call('open_existing', { packId: job.taken.pack_id, url: job.taken.url })
      : this.wb.client.call('open_pack', { id: job.id }));
  }
  async openFolder(): Promise<void> { if (this.#job) await this.wb.openExportFolder(this.#job); }
  async saveZip(): Promise<boolean> {
    const job = this.#jobAt;
    let saved: unknown = null;
    if (job) await this.#tell(job, async () => { saved = await this.wb.saveMap(job.id, true); });
    return saved !== null;
  }
  async savePack(): Promise<boolean> {
    const job = this.#jobAt;
    let saved: unknown = null;
    if (job) await this.#tell(job, async () => { saved = await this.wb.saveMapPack(job.id); });
    return saved !== null;
  }
  async expandToCopy(): Promise<void> {
    const job = this.#jobAt;
    if (!job || !job.is_map) return;
    const { id } = job;
    const quote = this.#finished.get(id)?.expandMap?.quote.quote;
    if (!quote) { await this.#readFinished(id); return; }
    const order: Order = {
      scope: pickWay(job.scope ?? {}, 'copy'),
      capUsd: quote.cap_usd,
      unpriced: quote.unpriced !== null,
    };
    await this.#tell(job, async () => {
      const going = await this.wb.client.call('resume_job', { id, order });
      this.wb.keep(going);
      this.#follow(going);
    });
  }
  /** The pictures no model could read, and what is in them. */
  async readPictures(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    const { id } = job;
    const quote = this.#finished.get(id)?.pictures?.quote;
    if (!quote) { await this.#readFinished(id); return; }
    await this.#tell(job, async () => {
      const going = await this.wb.client.call('resume_job', { id, order: { capUsd: quote.cap_usd, unpriced: quote.unpriced !== null } });
      this.wb.keep(going);
      this.#follow(going);
    });
  }
  async retryLeft(): Promise<void> {
    const job = this.#jobAt;
    const read = job && this.#finished.get(job.id);
    if (!job || !read?.left.length || this.#retries.get(job.id)?.running) return;
    const { id } = job;
    const { client } = this.wb;
    // Without a price nothing is sent: it is asked for once more.
    const quote = read.retry?.quote;
    if (!quote) { this.#retries.delete(id); await this.#readFinished(id); return; }
    const price = { capUsd: quote.cap_usd, unpriced: quote.unpriced !== null };
    const say = (retry: Partial<Omit<DoneView['retry'], 'cost'>>) =>
      this.#retries.set(id, { running: null, fixed: null, problem: null, ...retry });
    say({ running: { done: 0, total: null } });
    try {
      const fixed = await this.wb.serial(id, async () => {
        const preview = await client.call('review_retranslate', { id, rows: read.left.map(row => row.id), price }, event => {
          if (event.event === 'progress') say({ running: { done: event.done, total: event.total } });
        });
        const rows = passingRows(preview);
        return rows.length ? (await client.call('review_commit', { id, preview, rows })).rows : 0;
      });
      // What it fixed goes wherever the translation went before.
      if (fixed && (job.applied || job.after?.copy)) await this.#take(id, 'place');
      if (fixed && job.publication) await this.#take(id, 'share');
      say({ fixed });
    } catch (error) { say({ problem: problemOf(error) }); }
    await this.#readFinished(id);
  }
  async reviewAll(): Promise<void> {
    const job = this.#jobAt;
    if (!job) return;
    const { id } = job;
    const quote = this.#finished.get(id)?.review?.quote;
    if (!quote) { await this.#readFinished(id); return; }
    // Where the translation goes stays as the job has it.
    const order: Order = { capUsd: quote.cap_usd, unpriced: quote.unpriced !== null };
    await this.#tell(job, async () => {
      const going = await this.wb.client.call(this.#readsRest(job) ? 'resume_job' : 'review_job', { id, order });
      this.wb.keep(going);
      this.#follow(going);
    });
  }
  async deleteJob(id: string): Promise<void> {
    if (!await this.wb.deleteJobs([id])) return;
    this.#finished.delete(id);
    this.#progress.delete(id);
    if (this.#job === id) { this.#job = null; this.step = 'packs'; }
  }

  // --- telling it in words ---

  chatRun(of: ChatRunOf): ChatRun | null {
    if ('refused' in of) return { state: 'refused', why: 'one_per_message', job: this.#cards.find(card => card.id === of.refused) ?? null };
    if ('job' in of) {
      const job = this.#cards.find(card => card.id === of.job);
      return job ? { state: ['done', 'stopped'].includes(job.status) ? 'ended' : 'running', job } : { state: 'cancelled' };
    }
    const scan = this.wb.scan;
    const offer = scan?.offers.find(offer => offer.preset === this.#chosen) ?? scan?.offers[0];
    if (!scan || !offer || !this.wb.folder) return null;
    return {
      state: 'price', pack: this.#factsOf(this.wb.folder, this.wb.selectedInstance), lines: offer.quote.lines, preset: offer.preset,
      minutes: offer.quote.minutes, cost: this.#cost(offer.quote, offer.translate),
    };
  }
}
