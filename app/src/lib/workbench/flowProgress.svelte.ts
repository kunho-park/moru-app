import { SvelteMap } from 'svelte/reactivity';
import { progressOf, type Crew, type LiveLine, type LiveTerm, type ReadingSample, type StageId, type StageView } from './flow';
import type { Range } from './flowFigures';
import type { JobEvent, PrepPhase } from './ipc';

/** A line on its way to a model has names for its codes; a person reads the words. */
const shown = (text: string) => text.replace(/\{\{(?:ARG|VAR)\d*\}\}/g, '…').replace(/\{\{BR\d*\}\}/g, ' ').replace(/\{\{[A-Z]+\d*\}\}/g, '');

const linesKept = 60;
const termsKept = 24;
const parts: StageId[] = ['pictures', 'brief', 'terms', 'translate', 'review', 'redo', 'place', 'share'];
type Batch = Extract<JobEvent, { event: 'batch_started' }>['stage'];
/** The part of a job a batch belongs to. */
export function partOf(batch: Batch): StageId {
  switch (batch) {
    case 'pictures': case 'brief': case 'terms': case 'review': case 'redo': return batch;
    case 'merge': return 'review';
    default: return 'translate';
  }
}

/** What is kept of a job's progress while no window is open. */
export type KeptProgress = { progress: number; at: StageId | null; counts: JobProgress['counts'] };

/** How far one job is, from what its runs say. Its number only grows, also when the job stops and goes on. */
export class JobProgress {
  progress = $state<number | null>(null);
  at = $state<StageId | null>(null);
  counts = $state.raw<Partial<Record<StageId, { done: number; total: number }>>>({});
  /** Pictures in the pictures stage that failed to be read in this run. */
  picturesUnread = $state(0);
  /** Requests out now, by number. */
  open = new SvelteMap<number, { part: StageId; file: string }>();
  files = new SvelteMap<string, { done: number; total: number }>();
  live = $state.raw<LiveLine[]>([]);
  fixes = $state(0);
  terms = $state.raw<LiveTerm[]>([]);
  reading = $state.raw<ReadingSample[]>([]);
  phase = $state<PrepPhase | null>(null);
  usd = $state(0);
  atOnce = $state<number | null>(null);
  slowed = $state.raw<{ until: number | null; atOnce: number } | null>(null);
  switched = $state.raw<Partial<Record<'translate' | 'terms' | 'review', string>>>({});
  /** Nothing is sent yet: the run gets ready. */
  starting = $state(true);
  over = false;
  linesPerMinute = $state<number | null>(null);
  minutesLeft = $state.raw<Range | null>(null);
  #lines = 0;
  #from: { time: number; progress: number } | null = null;
  #linesFrom: { time: number; done: number } | null = null;

  constructor(kept?: KeptProgress) {
    if (!kept) return;
    this.progress = kept.progress;
    this.at = kept.at;
    this.counts = kept.counts;
  }

  get crew(): Crew {
    const crew: Crew = { pictures: 0, terms: 0, translate: 0, review: 0, redo: 0 };
    for (const { part } of this.open.values()) {
      if (part === 'pictures') crew.pictures = (crew.pictures ?? 0) + 1;
      else crew[part === 'review' || part === 'redo' || part === 'translate' ? part : 'terms']++;
    }
    return crew;
  }

  /** The job's own `stages`, as far as they are. */
  views(stages: readonly StageId[], over = false): StageView[] {
    const at = this.at ? parts.indexOf(this.at) : -1;
    return stages.map(id => {
      const { done, total } = this.counts[id] ?? { done: 0, total: 0 };
      const place = parts.indexOf(id);
      return {
        id,
        state: over || place < at ? 'done' : place === at ? 'doing' : 'todo',
        done,
        total,
        ...(id === 'pictures' && this.picturesUnread > 0 ? { unread: this.picturesUnread } : {}),
      };
    });
  }

  hear(message: JobEvent, stages: readonly StageId[], now = Date.now()): void {
    switch (message.event) {
      case 'job':
        this.open.clear();
        this.files.clear();
        this.reading = [];
        this.phase = null;
        this.starting = true;
        this.picturesUnread = 0;
        this.usd = 0;
        this.slowed = null;
        this.atOnce = message.job.max_concurrent;
        this.#from = this.#linesFrom = null;
        this.linesPerMinute = null;
        this.minutesLeft = null;
        return;
      case 'preparing':
        this.phase = message.phase;
        return;
      case 'stage':
        this.counts = { ...this.counts, [message.stage]: { done: message.done, total: message.total } };
        this.#reach(message.stage);
        break;
      case 'batch_started': {
        const part = partOf(message.stage);
        this.starting = false;
        this.phase = null;
        this.open.set(message.request_id, { part, file: message.file });
        if (message.samples.length > 0) {
          this.reading = message.samples.slice(0, 4).map((sample) => ({
            stage: part,
            file: message.file,
            key: sample.key,
            source: shown(sample.source),
          }));
        }
        this.#reach(part);
        this.#from ??= { time: now, progress: this.progress ?? 0 };
        break;
      }
      case 'batch_finished': {
        const active = this.open.get(message.request_id);
        this.open.delete(message.request_id);
        if (active?.part === 'pictures' && message.status === 'error') this.picturesUnread++;
        break;
      }
      case 'progress': this.files.set(message.file, { done: message.done, total: message.total }); break;
      case 'entry_done':
        this.#show({ kind: 'line', id: ++this.#lines, file: message.file, key: message.key, source: message.source, text: message.translated });
        break;
      case 'corrected':
        this.fixes++;
        this.#show({ kind: 'fix', id: ++this.#lines, file: message.file, key: message.key, source: message.source,
          before: message.before, text: message.after, category: message.category, reason: message.reason });
        break;
      case 'term_message': {
        const { kind, term, decided, rows } = message.message;
        // An answer without a word of its own keeps the source's.
        if (term.trim() && kind !== 'curated') this.#name({ source: term.trim(), target: decided ?? (kind === 'answer' ? term.trim() : null), rows });
        return;
      }
      case 'named': this.#name(message); return;
      case 'usage': this.usd = message.usage.cost; return;
      case 'throttled':
        this.slowed = message.until_ms === null && this.atOnce !== null && message.at_once >= this.atOnce
          ? null : { until: message.until_ms, atOnce: message.at_once };
        return;
      case 'model_switched': {
        const role = message.role === 'review_merge' ? 'review' : message.role;
        this.switched = { ...this.switched, [role]: message.to };
        return;
      }
      case 'paused': this.open.clear(); return;
      default: return;
    }
    this.progress = Math.max(this.progress ?? 0, progressOf(this.views(stages)));
    this.#pace(now);
  }

  /** The run is over: nothing is out any more. `through`: and neither is anything left of the job. */
  end(through: boolean): void {
    this.over = through;
    this.open.clear();
    this.starting = false;
    this.slowed = null;
    this.minutesLeft = null;
  }

  /** A question about terms in the middle of the lines does not take the job back. */
  #reach(part: StageId): void {
    if (!this.at || parts.indexOf(part) > parts.indexOf(this.at)) this.at = part;
  }

  #name({ source, target, rows, before = null, why = null }: LiveTerm): void {
    const lower = source.toLocaleLowerCase();
    this.terms = [{ source, target, rows, before, why }, ...this.terms.filter(term => term.source.toLocaleLowerCase() !== lower)].slice(0, termsKept);
  }

  #show(line: LiveLine): void {
    this.live = [line, ...this.live.slice(0, linesKept - 1)];
  }

  #pace(now: number): void {
    const done = this.counts.translate?.done ?? 0;
    if (this.at === 'translate' && this.#from) this.#linesFrom ??= { time: now, done };
    const lines = this.#linesFrom;
    if (lines && this.at === 'translate' && now - lines.time > 15_000) {
      this.linesPerMinute = Math.round((done - lines.done) * 60_000 / (now - lines.time));
    }
    const from = this.#from;
    const gained = (this.progress ?? 0) - (from?.progress ?? 0);
    if (from && now - from.time > 20_000 && gained > 0.02) {
      const left = (1 - (this.progress ?? 0)) / gained * (now - from.time) / 60_000;
      this.minutesLeft = [left * 0.8, left * 1.3];
    }
  }
}
