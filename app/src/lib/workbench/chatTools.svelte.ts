import { chatCopy, type ChatWord } from './chatCopy';
import {
  basename, errorDetail,
  type ExportOptions, type Job, type LanguagePair, type ReviewPreview, type ReviewRow, type ReviewTerm, type Scan, type ToolReply,
  type LeftOut, type Scope, type ScopeUnit, type Withheld,
} from './ipc';
import { unreadableChunks } from './mapCopy';
import { matchingPacks } from './packIntent';
import { hasBatchRoute, isLocalProvider, isPlan } from './providers';
import type { ReviewDesk } from './ReviewDesk.svelte';
import { blocked } from './reviewText';
import { findUnits, kindRows, kindWords, pickKind, pickUnit, textKinds, unitName, unitRows } from './scope';
import type { JobRun } from './run.svelte';
import { estimate, unpricedApi, jobName, type SettingsPage, type Thread, type WorkbenchState } from './state.svelte';
import { withheldCount } from './withheld';

// What the chat model's tools do, with the calls the buttons and slash commands
// make. Every result is data for the model: short lists, clipped text, no paths.

export type ToolStatus = 'running' | 'done' | 'declined' | 'failed' | 'refused' | 'cancelled';
/** Why a chat message stopped: the person left its conversation, or changed the pack or languages it was about. */
export type TurnStop = 'left' | 'pack';
type Args = Record<string, unknown>;
type RowRef = { file: string; key: string };

/** One chat message, pinned to the conversation, pack and languages the window
 * showed when it was sent. Its tools act on these, never on what is selected later. */
export class Turn {
  readonly id = crypto.randomUUID();
  /** While its own attach_pack changes the pack. */
  attaching = false;
  stopped: TurnStop | null = null;
  readonly #cards = new Set<ToolCard>();

  constructor(readonly thread: Thread, public job: string | null, public folder: string | null, public pair: LanguagePair) {}

  track(card: ToolCard): void {
    this.#cards.add(card);
    if (this.stopped) card.stop(this.stopped);
  }

  stop(cause: TurnStop): void {
    if (this.stopped) return;
    this.stopped = cause;
    for (const card of this.#cards) card.stop(cause);
  }
}

/** Why `turn` may no longer act, if it may not. */
export function refusal(wb: WorkbenchState, turn: Turn): TurnStop | null {
  if (turn.stopped) return turn.stopped;
  if (wb.thread !== turn.thread || wb.jobOf(turn.thread) !== turn.job) return 'left';
  if (turn.job === null && (wb.attaching || wb.folder !== turn.folder
    || wb.pair.source !== turn.pair.source || wb.pair.target !== turn.pair.target)) return 'pack';
  return null;
}

/** The answer a stopped message's tool calls get: nothing was done. */
export function stopReply(cause: TurnStop): ToolReply {
  return { status: 'failed', error: stoppedFor[cause] };
}

const stoppedFor: Record<TurnStop, string> = {
  left: 'Stopped: the person left this conversation. Nothing was done.',
  pack: 'Stopped: the attached pack or its languages changed. Nothing was done.',
};

/** One tool call in the conversation: what ran, with which values, and how it ended. */
export class ToolCard {
  status = $state<ToolStatus>('running');
  /** Labels and numbers. */
  summary = $state<string | null>(null);
  /** A failure's raw cause. */
  error = $state<string | null>(null);
  /** ask_person: the person's answer; null when skipped. */
  answer = $state<string | null | undefined>(undefined);
  /** Why the card stopped with its chat message. */
  stopped = $state<TurnStop | null>(null);
  readonly question: { text: string; choices: string[] } | null;
  #answered: ((answer: string | null) => void) | null = null;

  constructor(readonly tool: string, readonly args: Args) {
    this.question = tool === 'ask_person' && typeof args.question === 'string' && Array.isArray(args.choices)
      ? { text: args.question, choices: args.choices.filter((choice): choice is string => typeof choice === 'string') }
      : null;
  }

  static refused(tool: string, error: string): ToolCard {
    const card = new ToolCard(tool, {});
    card.status = 'refused';
    card.error = error;
    return card;
  }

  /** ask_person waits here for a button, typed text, or a skip. */
  answered(): Promise<string | null> {
    // Executor form: the webview targets ES2023, which has no Promise.withResolvers.
    return new Promise(resolve => { this.#answered = resolve; });
  }

  choose(answer: string | null): void {
    if (this.answer !== undefined || !this.#answered) return;
    this.answer = answer;
    this.#answered(answer);
    this.#answered = null;
  }

  /** The chat message stopped: a running call ends, and a question no longer waits. */
  stop(cause: TurnStop): void {
    if (this.status !== 'running') return;
    this.status = 'cancelled';
    this.stopped = cause;
    this.#answered?.(null);
    this.#answered = null;
  }

  settle(reply: ToolReply): void {
    if (this.status !== 'running') return;
    this.status = reply.status;
    if (reply.status === 'failed') this.error = errorDetail(reply.error);
  }
}

const done = (result: unknown): ToolReply => ({ status: 'done', result });
const failed = (error: string): ToolReply => ({ status: 'failed', error });
const declined: ToolReply = { status: 'declined' };
const cancelled = 'Cancelled by the user.';
const noJob = 'This conversation has no job. Its translation starts with start_translation.';
const jobConversation = 'This conversation is about a job. A new translation starts from 새 번역 in the sidebar.';
const noPack = 'No pack is attached. Use find_packs and attach_pack first.';
const mapCopy = 'A map is never published or applied: its translation is a copy of the map, saved with export.';
const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));

function text(value: unknown): string | undefined {
  return typeof value === 'string' ? value : undefined;
}

function clip(value: string | null | undefined, max = 300): string | null {
  if (value == null) return null;
  const chars = Array.from(value);
  return chars.length > max ? `${chars.slice(0, max).join('')}…` : value;
}

function packFacts(wb: WorkbenchState) {
  if (!wb.folder) return null;
  const pack = wb.selectedInstance;
  return {
    name: wb.folderName, version: pack?.version ?? null, minecraft: pack?.minecraft_version ?? null, loader: pack?.loader ?? null,
    minecraft_map: pack?.map || undefined, example: wb.example || undefined,
  };
}

function checkFacts(scan: Scan) {
  return {
    source: scan.source, target: scan.target, files: scan.files, lines: scan.entries, translated: scan.existing,
    left: scan.pending, unsupported_files: scan.unsupported.length, manual_review: scan.manual_review.length,
    minecraft: scan.minecraft_version, left_out: scan.left_out?.files ? scan.left_out : undefined,
    map: scan.map ? { ...scan.map.sources, kept_in_source: scan.map.left.length, unreadable_chunks: unreadableChunks(scan.map) || undefined } : undefined,
  };
}

function runFacts(run: JobRun) {
  return {
    done: run.done, total: run.total, failed: run.failures, phase: run.ended === null ? run.preparing?.phase ?? null : null,
    pause: run.pause?.reason ?? null, signal: run.signal, cost_usd: run.usage?.cost ?? null, error: clip(run.error),
  };
}

function jobFacts(wb: WorkbenchState, job: Job) {
  return {
    name: jobName(job), state: wb.jobStatus(job), source: job.source, target: job.target, model: job.model,
    version: job.instance?.version ?? null, published: job.publication ? !job.publication.changed || 'changed since' : false,
    minecraft_map: job.is_map || undefined, example: job.is_example || undefined, scripted: job.is_mock || undefined,
    left_out: job.left_out?.files ? job.left_out : undefined, waits_for: job.pause?.reason,
    ai_review: wb.reviewDesk?.id === job.id && wb.reviewDesk.aiRun ? { done: wb.reviewDesk.aiRun.done, total: wb.reviewDesk.aiRun.total } : undefined,
    resumes_by_itself: job.auto_resume?.at_ms ? new Date(job.auto_resume.at_ms).toISOString() : undefined,
  };
}

/** What the window shows of a conversation, sent with each message as data. */
export function chatState(wb: WorkbenchState, jobId: string | null): unknown {
  const settings = wb.settings;
  const translate = settings?.translate_model || null;
  const models = {
    chat: settings?.lead_model || null, translate,
    translate_local: translate ? isLocalProvider(translate.split('/', 1)[0] ?? '') : null,
    review: settings?.review_model || null,
  };
  const job = jobId ? wb.jobs.find(item => item.id === jobId) : null;
  if (job) {
    const run = wb.runs.get(job.id);
    return { conversation: 'job', job: jobFacts(wb, job), run: run ? runFacts(run) : null, models };
  }
  const live = wb.liveId ? wb.jobs.find(item => item.id === wb.liveId) : null;
  const offer = wb.existing.offer(wb.folder, wb.pair.target);
  return {
    conversation: 'new translation', pack: packFacts(wb), pair: wb.pair,
    check: wb.checked ? checkFacts(wb.checked) : null,
    on_moru: offer ? { made_for_version: offer.modpack_version, installed_version: offer.version, exact: offer.exact } : null,
    other_translation_running: live ? jobName(live) : null, models,
  };
}

function rowFacts(row: ReviewRow) {
  return {
    file: row.id.file, key: row.id.key, source: clip(row.source_text, 400), translation: clip(row.translated_text, 400),
    status: row.status, problems: row.errors.slice(0, 3).map(error => clip(error, 200)),
    reviewed: row.reviewed || undefined, edited: row.changed || undefined,
  };
}

function previewFacts(preview: ReviewPreview) {
  const blockedRows = preview.changes.filter(blocked).length;
  return {
    proposed: preview.changes.length - blockedRows, blocked: blockedRows, failed: preview.failures.length,
    samples: preview.changes.slice(0, 5).map(change => ({
      file: change.id.file, key: change.id.key, before: clip(change.before, 200), after: clip(change.after, 200),
      problems: change.issues.length ? change.issues.slice(0, 2).map(issue => clip(issue.message, 160)) : undefined,
    })),
    failures: preview.failures.slice(0, 5).map(failure => ({ file: failure.id.file, key: failure.id.key, errors: failure.errors.slice(0, 2).map(error => clip(error, 160)) })),
    where: 'The review panel shows the proposal; the person applies it there.',
  };
}

/** The checked pack's start row would publish; the chat can only keep a translation private. */
function publishes(wb: WorkbenchState, job: Job | null): boolean {
  if (job) return Boolean(wb.webOrigin && !job.is_example && !job.is_mock && !job.is_map && wb.settings?.auto_upload && job.auto_publish);
  return Boolean(wb.webOrigin && !wb.example && wb.selectedInstance?.name && !wb.selectedInstance.map && wb.settings?.auto_upload);
}

/** Once the person answered the start dialog, or none was needed: the lanes run. */
function admitted(run: JobRun): boolean {
  return run.total !== null || run.phases.some(stage => stage.phase === 'approval' && stage.ended !== null && !stage.stopped);
}

/** Wait until a run passed its start dialog or ended. */
async function started(wb: WorkbenchState, turn: Turn, run: JobRun, finished: Promise<void>, card: ToolCard): Promise<ToolReply> {
  while (run.ended === null && !admitted(run)) await Promise.race([finished, wait(150)]);
  const job = run.result?.job ?? wb.jobs.find(item => item.id === wb.liveId);
  if (admitted(run)) {
    // The conversation is the job's from now on.
    turn.job = wb.jobOf(turn.thread);
    card.summary = job ? jobName(job) : null;
    return done({ started: true, job: job ? jobName(job) : null, state: run.result?.job.state ?? 'running', lines: run.total });
  }
  if (run.error) return failed(run.error);
  if (run.result) return done({ started: false, state: run.result.job.state });
  return declined;
}

async function deskFor(wb: WorkbenchState, turn: Turn): Promise<ReviewDesk | string> {
  const id = turn.job;
  const job = id ? wb.jobs.find(item => item.id === id) : null;
  if (!id || !job) return noJob;
  if (wb.jobRunning(job)) return 'The job is running. Review opens once it pauses or finishes.';
  const desk = wb.reviewDesk;
  if (!desk || desk.id !== id) return 'Review is not available for this job now.';
  await desk.ensureLoaded();
  while (desk.busy === 'load') await wait(100);
  if (!desk.loaded) return desk.problem ?? 'The review rows could not be read.';
  if (desk.busy) return 'The review panel is busy with another change. Try again when it finishes.';
  return desk;
}

function resolveRows(desk: ReviewDesk, refs: readonly RowRef[]): ReviewRow[] | string {
  const byRef = new Map(desk.rows.map(row => [`${row.id.file}\n${row.id.key}`, row]));
  const rows: ReviewRow[] = [];
  const missing: string[] = [];
  for (const ref of refs) {
    const row = byRef.get(`${ref.file}\n${ref.key}`);
    if (row) rows.push(row); else missing.push(`${ref.file} ${ref.key}`);
  }
  return missing.length ? `Unknown rows: ${missing.slice(0, 5).join(', ')}. Read them with list_rows.` : rows;
}

function refs(value: unknown): RowRef[] | null {
  return Array.isArray(value) ? value.filter((row): row is RowRef => typeof row?.file === 'string' && typeof row?.key === 'string') : null;
}

/** The pack a message is about, by mod and kind, with what is left out of it; a string says why there is none. */
async function contents(wb: WorkbenchState, turn: Turn): Promise<{ units: ScopeUnit[]; scope: Scope } | string> {
  if (!turn.job) {
    const scan = wb.checked;
    if (!scan) return turn.folder ? 'Check the pack first with check_pack.' : noPack;
    return { units: scan.units ?? [], scope: scan.scope ?? {} };
  }
  const job = wb.jobs.find(item => item.id === turn.job);
  if (!job) return noJob;
  if (wb.jobRunning(job)) return 'The job is running. What it translates can change once it pauses or finishes.';
  return wb.jobScope(job.id);
}

/** Run one tool call of `turn`; any throw becomes the failure the model reads. */
export async function runTool(wb: WorkbenchState, turn: Turn, card: ToolCard): Promise<ToolReply> {
  try {
    const stale = refusal(wb, turn);
    if (stale) {
      wb.stopTurn(turn, stale);
      return failed(stoppedFor[stale]);
    }
    const reply = await run(wb, turn, card);
    return turn.stopped ? failed(stoppedFor[turn.stopped]) : reply;
  } catch (error) {
    const detail = errorDetail(error);
    return detail === cancelled ? declined : failed(detail);
  }
}

async function run(wb: WorkbenchState, turn: Turn, card: ToolCard): Promise<ToolReply> {
  const t = chatCopy(wb.locale);
  const args = card.args;
  const count = (word: ChatWord, n: number) => t[word].replace('{n}', wb.number(n));
  const jobId = turn.job;
  const job = jobId ? wb.jobs.find(item => item.id === jobId) ?? null : null;
  // Checked again right before an action that waited on something else first.
  const gone = () => {
    const stale = refusal(wb, turn);
    if (stale) wb.stopTurn(turn, stale);
    return stale ? failed(stoppedFor[stale]) : null;
  };
  switch (card.tool) {
    case 'find_packs': {
      await wb.loadLaunchers();
      const list = wb.launchers;
      if (!list) return failed(wb.launcherError ?? 'The launcher list could not be read.');
      const query = text(args.query)?.trim();
      const found = query ? matchingPacks(list.instances, query) : list.instances;
      card.summary = count('packs', found.length);
      return done({
        total: found.length,
        packs: found.slice(0, 40).map(pack => ({
          id: pack.id, name: pack.name, launcher: pack.launcher, version: pack.version, minecraft: pack.minecraft_version,
          loader: pack.loader, attached: pack.path === wb.folder || undefined,
        })),
      });
    }
    case 'attach_pack': {
      if (jobId) return failed(jobConversation);
      if (wb.live) return failed('A translation is running; attach another pack after it starts or stops.');
      turn.attaching = true;
      let attached: boolean;
      try { attached = await wb.choosePack(text(args.pack_id) ?? ''); } finally { turn.attaching = false; }
      if (!attached) {
        return failed(wb.launcherError ?? (wb.attaching || wb.scanning ? 'The app is busy attaching or checking a pack.' : 'The pack could not be attached.'));
      }
      // The message now speaks of this pack.
      turn.folder = wb.folder;
      turn.pair = { ...wb.pair };
      return checked(wb, card);
    }
    case 'check_pack': {
      if (jobId) return failed(jobConversation);
      if (!turn.folder) return failed(noPack);
      const source = text(args.source);
      const target = text(args.target);
      if (source) wb.source = source;
      if (target) wb.target = target;
      turn.pair = { ...wb.pair };
      if (!wb.validPair) return failed('Choose two different Minecraft language codes.');
      if (!await wb.scanSelected()) return failed(wb.notice?.detail ?? 'The check did not finish.');
      return checked(wb, card);
    }
    case 'find_existing': {
      if (jobId) return failed(jobConversation);
      if (!turn.folder) return failed(noPack);
      if (wb.selectedInstance?.map) return failed('moru.gg has translations of modpacks, not of maps.');
      const found = await wb.existing.fetch(turn.folder, turn.pair.target);
      const site = wb.webOrigin?.replace(/^https?:\/\//, '') ?? 'moru.gg';
      if (!found) {
        card.summary = t.notOnSite.replace('{site}', site);
        return done({ found: false });
      }
      card.summary = `${found.exact ? wb.text.existingOnSite.replace('{site}', site) : wb.text.existingEarlier} · ${found.modpack_version}`;
      return done({
        found: true, exact: found.exact, made_for_version: found.modpack_version, installed_version: found.version,
        files: found.files, downloads: found.downloads, page: found.url,
      });
    }
    case 'estimate': {
      if (jobId) return failed(jobConversation);
      const scan = wb.checked;
      if (!scan) return failed(wb.folder ? 'Check the pack first with check_pack.' : noPack);
      const model = wb.settings?.translate_model;
      if (!model) return failed('No translation model is set. Open the models window.');
      const local = isLocalProvider(model.split('/', 1)[0] ?? '');
      const quota = isPlan(model);
      const effort = wb.settings?.model_efforts[model] ?? null;
      // The figure counts what a set effort thinks. A job started from here goes slow as the settings say.
      const slow = Boolean(wb.settings?.translation.slow) && hasBatchRoute(model);
      const unpriced = unpricedApi(scan, slow);
      const range = local || quota || unpriced ? null : estimate(scan, slow);
      card.summary = unpriced ? wb.text.unpricedApi : local ? wb.text.localCost : quota ? wb.text.planQuota
        : range ? `${wb.money(range.low)}${range.high === range.low ? '' : `–${wb.money(range.high)}`}` : wb.text.noEstimate;
      return done({
        model, lines: scan.pending, local, plan_quota: quota, reasoning_effort: effort,
        unpriced_api: unpriced,
        expected_usd: range?.low ?? null, conservative_usd: range?.high ?? null,
      });
    }
    case 'start_translation': {
      if (jobId) return failed(jobConversation);
      if (wb.live) return failed('Another translation is running. Pause it or wait until it ends.');
      if (!wb.settings?.translate_model) return failed('No translation model is set. Open the models window.');
      if (!turn.folder) return failed(noPack);
      if (!wb.checked && !await wb.scanSelected()) return failed(wb.notice?.detail ?? 'The check did not finish.');
      const scan = wb.checked;
      if (!scan?.entries) return failed('The pack has no lines in the source language.');
      if (!scan.pending) return done({ started: false, reason: 'Every line already has a translation.' });
      // Nothing starts for a pack or conversation the person has since left.
      const stale = gone();
      if (stale) return stale;
      // Asking for the translation answers moru.gg's card the way 그래도 번역 does.
      wb.existing.decline(turn.folder, turn.pair.target);
      const finished = wb.runTranslation(null, publishes(wb, null) && args.publish !== false);
      const run = wb.live;
      if (!run) return failed('The translation did not start.');
      return started(wb, turn, run, finished, card);
    }
    case 'control_translation': {
      const action = text(args.action);
      if (action === 'resume') {
        if (!job) return failed(noJob);
        if (!wb.canResume(job)) {
          return failed(wb.live ? 'Another translation is running.' : job.state === 'completed' ? 'The job is finished.' : 'This job cannot be resumed.');
        }
        const finished = wb.runTranslation(job.id, publishes(wb, job));
        const run = wb.live;
        if (!run) return failed('The translation did not resume.');
        return started(wb, turn, run, finished, card);
      }
      const run = wb.live;
      if (!job || !run || wb.liveId !== job.id) return failed('No translation of this conversation is running.');
      if (!run.canInterrupt) return failed('The run is saving its results and can no longer pause or stop.');
      if (action === 'stop') {
        wb.open('cancel', job.id);
        return done({ confirmation: 'The stop confirmation is open; the person decides.' });
      }
      if (run.signal !== 'pause') await wb.signal(job.id, 'pause');
      if (run.signal !== 'pause') return failed(wb.notice?.detail ?? 'The pause did not reach the run.');
      return done({ pausing: true, note: 'Batches in flight finish first; nothing done is lost.' });
    }
    case 'translation_status':
      return done(chatState(wb, jobId));
    case 'list_rows': {
      if (!job) return failed(noJob);
      if (wb.jobRunning(job)) return failed('The job is running. Its rows can be read once it pauses or finishes.');
      const filter = text(args.filter) ?? 'all';
      let rows = await wb.serial(job.id, () => wb.client.call('review_rows', {
        id: job.id, filter: filter === 'failed' || filter === 'warning' || filter === 'pending' ? filter : 'all',
      }));
      if (filter === 'edited') rows = rows.filter(row => row.changed);
      const query = text(args.query)?.trim().toLocaleLowerCase();
      if (query) rows = rows.filter(row => [row.id.key, row.id.file, row.source_text, row.translated_text].some(value => value?.toLocaleLowerCase().includes(query)));
      const limit = typeof args.limit === 'number' ? Math.min(50, Math.max(1, args.limit)) : 20;
      card.summary = count('lines', rows.length);
      return done({ total: rows.length, rows: rows.slice(0, limit).map(rowFacts) });
    }
    case 'propose_edits': {
      const desk = await deskFor(wb, turn);
      if (typeof desk === 'string') return failed(desk);
      const edits = Array.isArray(args.edits) ? args.edits as (RowRef & { text: string })[] : [];
      const rows = resolveRows(desk, edits);
      if (typeof rows === 'string') return failed(rows);
      const preview = await desk.client.call('review_edit', { id: desk.id, edits: rows.map((row, i) => ({ id: row.id, text: edits[i]!.text })) });
      const stale = gone();
      if (stale) return stale;
      desk.add(preview);
      wb.doCommand('review');
      return proposal(card, count, preview);
    }
    case 'propose_replace': {
      const desk = await deskFor(wb, turn);
      if (typeof desk === 'string') return failed(desk);
      const find = text(args.find) ?? '';
      const picked = refs(args.rows);
      const rows = picked ? resolveRows(desk, picked) : null;
      if (typeof rows === 'string') return failed(rows);
      const ids = rows?.map(row => row.id) ?? null;
      const termText = text(args.term);
      let term: ReviewTerm | null = null;
      let preview: ReviewPreview;
      if (termText) {
        const terms = await desk.client.call('review_terms', { id: desk.id, query: termText });
        term = terms.find(item => item.source.toLocaleLowerCase() === termText.toLocaleLowerCase()) ?? (terms.length === 1 ? terms[0]! : null);
        if (!term) return failed(`No glossary term "${termText}" in this job${terms.length ? `; close: ${terms.slice(0, 5).map(item => item.source).join(', ')}` : ''}.`);
        preview = await desk.client.call('review_term_replace', { id: desk.id, term, find, rows: ids });
      } else {
        preview = await desk.client.call('review_replace', { id: desk.id, filter: 'all', find, replacement: text(args.replacement) ?? '', rows: ids });
      }
      const stale = gone();
      if (stale) return stale;
      desk.stage(preview);
      wb.doCommand('review');
      const reply = proposal(card, count, preview);
      return term && reply.status === 'done' ? done({ ...reply.result as object, term: { source: term.source, target: term.target } }) : reply;
    }
    case 'retranslate_rows': {
      const desk = await deskFor(wb, turn);
      if (typeof desk === 'string') return failed(desk);
      if (job?.is_mock) return failed('A scripted test job cannot send rows to a model.');
      const picked = refs(args.rows);
      const rows = picked ? resolveRows(desk, picked) : desk.rows.filter(row => row.status === args.filter);
      if (typeof rows === 'string') return failed(rows);
      if (!rows.length) return failed('No rows match.');
      const before = desk.draft;
      wb.doCommand('review');
      await desk.retranslate(rows);
      if (desk.draft && desk.draft !== before) return proposal(card, count, desk.draft);
      return desk.problem ? failed(desk.problem) : declined;
    }
    case 'ai_review': {
      const running = wb.reviewDesk?.id === turn.job ? wb.reviewDesk : null;
      if (args.stop === true) {
        if (!running?.aiRun) return failed('No AI review of this job is running.');
        await running.stopAI();
        return done({ stopping: true, note: 'Requests already sent come back first; every finished suggestion is kept.' });
      }
      const desk = await deskFor(wb, turn);
      if (typeof desk === 'string') return failed(desk);
      if (!job || job.is_mock) return failed('A scripted test job cannot send rows to a model.');
      const model = wb.settings?.review_model || wb.settings?.translate_model || job.model;
      const picked = refs(args.rows);
      desk.selection.clear();
      if (picked) {
        const rows = resolveRows(desk, picked);
        if (typeof rows === 'string') return failed(rows);
        for (const row of rows) desk.select(row, true);
      }
      desk.requestAI();
      if (!desk.aiNext.length) {
        desk.aiConsent = false;
        return done({ reviewed: 0, note: 'No failed or warning rows are waiting for AI review.' });
      }
      wb.doCommand('review');
      const finished = desk.reviewAI(model);
      // Once the person approved, a long review goes on without this message.
      let approved: number | null = null;
      while (desk.aiRun && (approved === null || Date.now() - approved < 45_000)) {
        if (desk.aiRun.control) approved ??= Date.now();
        await Promise.race([finished, wait(250)]);
      }
      const { aiRun: run, aiEnd: end } = desk;
      if (!run && !end) return desk.aiError ? failed(desk.aiError) : declined;
      const suggestions = Object.fromEntries([...desk.aiGroups].map(([category, changes]) => [category, changes.length]));
      card.summary = count('proposed', Object.values(suggestions).reduce((sum, n) => sum + n, 0));
      return done({
        model: desk.aiModel, running: Boolean(run), reviewed: end ? end.reviewed : run!.done - run!.failed, failed: (end ?? run!).failed,
        left: end ? end.left : run!.total - run!.done, stopped_by: end?.stopped?.reason, suggestions,
        where: 'The review panel shows the suggestions; the person applies them there.',
      });
    }
    case 'glossary_terms': {
      if (!job) return failed(noJob);
      if (wb.jobRunning(job)) return failed('The job is running. Its glossary can be read once it pauses or finishes.');
      const terms = await wb.serial(job.id, () => wb.client.call('review_terms', { id: job.id, query: text(args.query) ?? '' }));
      card.summary = count('terms', terms.length);
      return done({
        total: terms.length,
        terms: terms.slice(0, 60).map(term => ({ source: term.source, target: term.target, scope: term.key_scope.length ? term.key_scope : undefined })),
      });
    }
    case 'add_term': {
      const pair = job ? { source: job.source, target: job.target } : wb.pair;
      if (!job && !wb.validPair) return failed('Choose two different Minecraft language codes.');
      const source = text(args.source) ?? '';
      const target = text(args.target) ?? '';
      const scope = Array.isArray(args.scope) ? args.scope.filter((glob): glob is string => typeof glob === 'string') : [];
      const values: Record<string, unknown> = { source_term: source, target_term: target, source: pair.source, target: pair.target };
      if (scope.length) values.scope = scope;
      // The toolbox's glossary form makes the same call.
      const result = await wb.client.call('toolbox_run', { runId: crypto.randomUUID(), id: 'glossary add', values, stdin: null }, () => {});
      if (result.exit_code !== 0) return failed('The glossary did not take the rule.');
      card.summary = `${source} → ${target}`;
      return done({ added: true, source, target, pair, scope: scope.length ? scope : undefined });
    }
    case 'open_window':
      return open(wb, turn, card, job);
    case 'export': {
      if (!job) return failed(noJob);
      if (job.state !== 'completed') return failed('Only a finished job can be exported.');
      if (job.is_map) {
        const saved = await wb.saveMap(job.id, args.zip === true);
        if (!saved) return declined;
        card.summary = basename(saved.path);
        return done({
          saved: basename(saved.path), zip: saved.zip, translated: saved.translated, kept_in_source: saved.left.length,
          ...leftBehind(saved.withheld),
        });
      }
      const options: ExportOptions = { bilingual: args.bilingual === true, per_mod: args.per_mod === true };
      const result = await wb.exportFiles(job.id, options);
      if (!result) return declined;
      card.summary = `${basename(result.directory)} · ${wb.text.files} ${wb.number(result.files.length)}`;
      return done({ folder: basename(result.directory), files: result.files.length, ...leftBehind(result.withheld) });
    }
    case 'apply_to_instance': case 'undo_apply': {
      if (!job) return failed(noJob);
      if (job.is_map) return failed(mapCopy);
      if (job.state !== 'completed') return failed('Only a finished job can be applied to its instance.');
      // Never says the game is closed: only the person's own answer in the app can.
      const outcome = card.tool === 'apply_to_instance'
        ? await wb.applies.apply(job.id, { language: args.language === true })
        : await wb.applies.undo(job.id);
      if (!outcome) return failed(wb.applies.get(job.id).error ?? 'The instance is busy with another apply or undo.');
      switch (outcome.status) {
        case 'applied': {
          const { applied, withheld } = outcome;
          card.summary = wb.text.saved;
          return done({
            applied: true, resource_pack: applied.resource_pack ? basename(applied.resource_pack) : null, enabled: applied.enabled,
            language: applied.language, files_created: applied.created, files_replaced: applied.replaced, ...leftBehind(withheld),
          });
        }
        case 'undone':
          card.summary = wb.text.saved;
          return done({ undone: true, changed_files_kept: outcome.kept });
        case 'running':
          return failed('Minecraft is running in that instance. Ask the person to close it first.');
        case 'other_job':
          return failed('Another job is applied to that instance. Undo that one first.');
        case 'unknown': {
          const stale = gone();
          if (stale) return stale;
          // The export window asks the person whether the game is closed.
          wb.open('export', job.id);
          return done({ waiting: 'The app could not tell whether the game is closed; the export window asks the person.' });
        }
      }
      return failed('The app could not apply this job.');
    }
    case 'publish': {
      if (!job) return failed(noJob);
      if (job.is_example || job.is_mock) return failed('Tutorial and scripted test jobs are never published.');
      if (job.is_map) return failed(mapCopy);
      if (job.state !== 'completed') return failed('Only a finished job can be published.');
      if (!wb.webOrigin) return failed('This app has no site to publish to.');
      if (job.publication_pending) return failed('An earlier publication is still being confirmed.');
      if (job.publication && !job.publication.changed) return done({ published: true, unchanged: true, page: job.publication.url });
      await wb.publish(job);
      const publication = wb.jobs.find(item => item.id === job.id)?.publication;
      card.summary = wb.text.publish;
      return done({ published: true, page: publication?.url ?? null, ...leftBehind(publication?.withheld) });
    }
    case 'ask_person': {
      if (!card.question) return failed('A question needs text and choices.');
      turn.thread.asking = card;
      const answer = await card.answered();
      if (turn.thread.asking === card) turn.thread.asking = null;
      if (turn.stopped) return failed(stoppedFor[turn.stopped]);
      card.summary = answer ?? t.skipped;
      return done(answer === null ? { answer: null, note: 'The person skipped the question.' } : { answer });
    }
    case 'pack_contents': {
      const pack = await contents(wb, turn);
      if (typeof pack === 'string') return failed(pack);
      const query = text(args.query)?.trim().toLocaleLowerCase();
      const rows = unitRows(pack.units, pack.scope)
        .filter(({ unit }) => !query || [unitName(unit, wb.locale), unit.root, ...unit.ids].some(name => name.toLocaleLowerCase().includes(query)));
      card.summary = (job ? job.is_map : wb.checked?.map)
        ? rows.slice(0, 4).map(({ unit }) => unitName(unit, wb.locale)).join(' · ') : count('mods', rows.length);
      return done({
        total: rows.length,
        mods: rows.slice(0, 40).map(({ unit, lines, existing, out }) => ({
          id: unit.ids[0] ?? unit.root, name: unitName(unit, wb.locale), lines, already_translated: existing, left_out: out === 'none' ? undefined : out,
        })),
        kinds: kindRows(pack.units, pack.scope).map(({ kind, lines, existing, out }) => (
          { kind, lines, already_translated: existing, left_out: out === 'none' ? undefined : out })),
      });
    }
    case 'leave_out': {
      const pack = await contents(wb, turn);
      if (typeof pack === 'string') return failed(pack);
      const names = Array.isArray(args.mods) ? args.mods.filter((name): name is string => typeof name === 'string') : [];
      const kinds = textKinds.filter(kind => Array.isArray(args.kinds) && args.kinds.includes(kind));
      const { found, unknown } = findUnits(pack.units, names, wb.locale);
      if (unknown.length) return failed(`Not in this pack: ${unknown.slice(0, 5).join(', ')}. pack_contents finds its mods.`);
      const out = args.put_back !== true;
      let { scope } = pack;
      for (const unit of found) scope = pickUnit(pack.units, scope, unit, out);
      for (const kind of kinds) scope = pickKind(scope, kind, out);
      const stale = gone();
      if (stale) return stale;
      let left: LeftOut | undefined;
      if (job) left = (await wb.setJobScope(job.id, scope)).left_out;
      else {
        if (!await wb.leaveOut(scope)) return failed(wb.notice?.detail ?? 'The choice was not kept.');
        left = wb.checked?.left_out;
      }
      card.summary = wb.text.leftOut.replace('{n}', wb.number(left?.lines ?? 0));
      return done({ left_out: left, lines_to_translate: job ? undefined : wb.checked?.pending });
    }
    default:
      return failed(`The app has no tool named ${card.tool}.`);
  }
}

/** What a delivery left in the source text, for the model to tell: the count and the first few causes. */
function leftBehind(withheld: Withheld | undefined) {
  if (!withheld || !(withheld.rows.length + withheld.files.length)) return {};
  return {
    lines_left_in_source: withheldCount(withheld),
    left_out: [
      ...withheld.files.slice(0, 5).map(({ file, reason }) => ({ file, reason: clip(reason, 200) })),
      ...withheld.rows.slice(0, 5).map(({ id, reasons }) => ({ file: id.file, key: id.key, reason: clip(reasons[0] ?? 'not translated', 200) })),
    ].slice(0, 5),
  };
}

function checked(wb: WorkbenchState, card: ToolCard): ToolReply {
  const scan = wb.checked;
  if (!scan) return failed(wb.notice?.detail ?? 'The pack was attached but its check did not finish.');
  const t = chatCopy(wb.locale);
  card.summary = [wb.folderName, t.lines.replace('{n}', wb.number(scan.entries)), t.left.replace('{n}', wb.number(scan.pending))].join(' · ');
  return done({ pack: packFacts(wb), check: checkFacts(scan) });
}

function proposal(card: ToolCard, count: (word: ChatWord, n: number) => string, preview: ReviewPreview): ToolReply {
  const facts = previewFacts(preview);
  card.summary = count('proposed', facts.proposed);
  return done(facts);
}

const reviewFilters: Record<string, true> = { failed: true, warning: true, edited: true };
const settingsPages: Record<string, true> = { settings: true, translation: true, export: true, glossary: true, shortcuts: true };

async function open(wb: WorkbenchState, turn: Turn, card: ToolCard, job: Job | null): Promise<ToolReply> {
  const args = card.args;
  const window = text(args.window);
  switch (window) {
    case 'review': {
      const desk = await deskFor(wb, turn);
      if (typeof desk === 'string') return failed(desk);
      const filter = text(args.filter);
      desk.filters.clear();
      if (filter && Object.hasOwn(reviewFilters, filter)) desk.filters.add(filter as 'failed' | 'warning' | 'edited');
      desk.query = text(args.query) ?? '';
      desk.selection.clear();
      wb.doCommand('review');
      card.summary = wb.text.review;
      return done({ opened: 'review', rows: desk.filtered.length });
    }
    case 'export': {
      if (!job) return failed(noJob);
      if (job.state !== 'completed') return failed('Only a finished job can be exported.');
      wb.notice = null;
      wb.dialog = { kind: 'export', id: job.id, export: { bilingual: args.bilingual === true, per_mod: args.per_mod === true } };
      card.summary = wb.text.export;
      return done({ opened: 'export' });
    }
    case 'publish': {
      if (!job) return failed(noJob);
      wb.open('publish', job.id);
      card.summary = wb.text.publish;
      return done({ opened: 'publish' });
    }
    case 'account': case 'models': case 'map':
      wb.open(window);
      card.summary = wb.text[window];
      return done({ opened: window });
    case 'settings': {
      const page = text(args.page) as SettingsPage | undefined;
      wb.openSettings(page && Object.hasOwn(settingsPages, page) ? page : 'settings');
      card.summary = wb.text.settings;
      return done({ opened: 'settings', page: page ?? 'settings' });
    }
    case 'packs':
      wb.notice = null;
      wb.dialog = { kind: 'folder', id: null, text: text(args.query) };
      card.summary = wb.text.installedPacks;
      return done({ opened: 'packs' });
    default:
      return failed(`The app has no window named ${window}.`);
  }
}

/** The values a card shows after the tool's name: what the model asked for, as data. */
export function cardDetail(wb: WorkbenchState, card: ToolCard): string | null {
  const args = card.args;
  const t = chatCopy(wb.locale);
  const quote = (value: unknown) => typeof value === 'string' ? `“${clip(value, 60)}”` : null;
  const status: Record<string, string> = { failed: wb.text.failed, warning: wb.text.warning, pending: wb.text.pending };
  const filter = typeof args.filter === 'string' ? status[args.filter] ?? null : null;
  switch (card.tool) {
    case 'find_packs': case 'glossary_terms': return quote(args.query);
    case 'attach_pack': return wb.launchers?.instances.find(pack => pack.id === args.pack_id)?.name ?? null;
    case 'check_pack': return args.source || args.target ? `${args.source ?? wb.pair.source} → ${args.target ?? wb.pair.target}` : null;
    case 'list_rows': return [filter, quote(args.query)].filter(Boolean).join(' · ') || null;
    case 'propose_edits': return Array.isArray(args.edits) ? t.lines.replace('{n}', wb.number(args.edits.length)) : null;
    case 'propose_replace': return `${quote(args.find)} → ${quote(args.replacement) ?? quote(args.term)}`;
    case 'retranslate_rows': case 'ai_review':
      return Array.isArray(args.rows) ? t.lines.replace('{n}', wb.number(args.rows.length)) : filter;
    case 'add_term': return `${quote(args.source)} → ${quote(args.target)}`;
    case 'pack_contents': return quote(args.query);
    case 'leave_out': return [
      ...Array.isArray(args.mods) ? args.mods.map(name => clip(text(name), 60)) : [],
      ...textKinds.filter(kind => Array.isArray(args.kinds) && args.kinds.includes(kind)).map(kind => wb.text[kindWords[kind]]),
    ].join(' · ');
    case 'open_window': {
      const names: Record<string, string> = {
        review: wb.text.review, export: wb.text.export, publish: wb.text.publish, account: wb.text.account,
        models: wb.text.models, settings: wb.text.settings, packs: wb.text.installedPacks, map: wb.text.map,
      };
      return typeof args.window === 'string' ? names[args.window] ?? null : null;
    }
    default: return null;
  }
}

const labels: Record<string, ChatWord> = {
  find_packs: 'find_packs', attach_pack: 'attach_pack', check_pack: 'check_pack', find_existing: 'find_existing',
  estimate: 'estimate', start_translation: 'start_translation', translation_status: 'translation_status',
  list_rows: 'list_rows', propose_edits: 'propose_edits', propose_replace: 'propose_replace',
  retranslate_rows: 'retranslate_rows', ai_review: 'ai_review', glossary_terms: 'glossary_terms', add_term: 'add_term',
  open_window: 'open_window', export: 'export', publish: 'publish', ask_person: 'ask_person',
  apply_to_instance: 'apply_to_instance', undo_apply: 'undo_apply', pack_contents: 'pack_contents', leave_out: 'leave_out',
};

/** The tool's name in the person's language. */
export function cardLabel(wb: WorkbenchState, card: ToolCard): string {
  const t = chatCopy(wb.locale);
  const action = text(card.args.action);
  if (card.tool === 'control_translation' && (action === 'pause' || action === 'resume' || action === 'stop')) return t[action];
  return Object.hasOwn(labels, card.tool) ? t[labels[card.tool]!] : `${t.tool} · ${clip(card.tool, 40)}`;
}

