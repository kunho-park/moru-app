import { LaneFiles } from './laneFiles.svelte';
import type { JobEvent, Pause, Preparing, PrepPhase, RunResult, TermMessage, Usage } from './ipc';
import { errorDetail, type DesktopClient } from './ipc';
import type { PaceStart } from './runFigures';
import { termLimit } from './termDesk';
import { createWorkerTranscript } from './workerTranscript';

// The diagnostic log carries metadata only. Source and reply previews live in
// the smaller, request-correlated transcript and are evicted together; term
// messages live in their own conversation, and budget and submit waits are states.
type LogEvent = Exclude<JobEvent, { event: 'job' | 'paused' | 'batch_started' | 'batch_finished' | 'entry_done' | 'entry_failed' | 'term_message' | 'budget_wait' | 'submit_wait' | 'throttled' }>
  | { event: 'job' }
  | { event: 'paused'; reason: Pause['reason'] }
  | { event: 'batch_started'; request_id: number; file: string; entries: number }
  | { event: 'batch_finished'; request_id: number }
  | { event: 'entry_failed'; file: string; key: string };

function metadata(message: Exclude<JobEvent, { event: 'entry_done' | 'term_message' | 'budget_wait' | 'submit_wait' | 'throttled' }>): LogEvent {
  switch (message.event) {
    case 'job': return { event: 'job' };
    case 'paused': return { event: 'paused', reason: message.pause.reason };
    case 'batch_started': return { event: message.event, request_id: message.request_id, file: message.file, entries: message.entries };
    case 'batch_finished': return { event: message.event, request_id: message.request_id };
    case 'entry_failed': return { event: message.event, file: message.file, key: message.key };
    default: return message;
  }
}

export class JobRun {
  started = $state<number | null>(null);
  ended = $state<number | null>(null);
  total = $state<number | null>(null);
  done = $state(0);
  failures = $state(0);
  pause = $state.raw<Pause | null>(null);
  /** Slow mode's batches at the provider and when the oldest went out (Unix ms). */
  remote = $state.raw<{ batches: number; since: number | null } | null>(null);
  /** Calls wait for budget room: holds are out and the cap is near, so the run goes slower. */
  budgetWait = $state(false);
  /** Slow mode: the provider throttled the last submission or could not be reached; the next goes then (Unix ms). */
  submitWait = $state<number | null>(null);
  /** The provider's rate limit slowed the run: when calls go again (Unix ms) and how many at once. */
  throttle = $state.raw<{ until: number | null; atOnce: number } | null>(null);
  /** The model each chain moved to in this run, by role. */
  switched = $state.raw<Partial<Record<'translate' | 'terms', string>>>({});
  usage = $state.raw<Usage | null>(null);
  result = $state.raw<RunResult | null>(null);
  error = $state<string | null>(null);
  signal = $state<'pause' | 'cancel' | null>(null);
  preparing = $state.raw<Preparing | null>(null);
  controlId = $state<string | null>(null);
  /** The run's ceiling on provider calls at once, and why the last change failed. */
  ceiling = $state<number | null>(null);
  ceilingError = $state<string | null>(null);
  #ceilingSent: Promise<unknown> = Promise.resolve();
  #ceilingKept: number | null = null;
  phases = $state<{phase: PrepPhase; started: number; ended: number | null; stopped?: boolean}[]>([]);
  /** Pace counts from the first batch, past the lines settled while preparing. */
  paceFrom = $state.raw<PaceStart | null>(null);
  canInterrupt = $derived(this.ended === null && this.preparing?.phase !== 'export' && this.preparing?.phase !== 'publish');
  readonly files = new LaneFiles();
  readonly workers = $state(createWorkerTranscript());
  /** This run's term conversation, oldest first, and the id it started from. */
  terms = $state.raw<TermMessage[]>([]);
  termsFrom = $state<number | null>(null);
  log = $state<{ sequence: number; time: number; message: LogEvent }[]>([]);
  #sequence = 0;

  accept(message: JobEvent): void {
    if (message.event === 'entry_done') return;
    const time = Date.now();
    this.started ??= time;
    // A state, not news: the log keeps neither its start nor its end.
    if (message.event === 'budget_wait') {
      this.budgetWait = message.waiting;
      return;
    }
    if (message.event === 'submit_wait') {
      this.submitWait = message.until_ms;
      return;
    }
    if (message.event === 'throttled') {
      // Back at the job's own ceiling with nothing to wait for, it is over.
      const over = message.until_ms === null && this.ceiling !== null && message.at_once >= this.ceiling;
      this.throttle = over ? null : { until: message.until_ms, atOnce: message.at_once };
      return;
    }
    if (message.event === 'term_message') {
      this.termsFrom ??= message.message.id;
      this.terms = [...this.terms.slice(1 - termLimit), message.message];
      return;
    }
    if (message.event === 'preparing') {
      const previousPhase = this.preparing?.phase;
      this.preparing = message;
      if (previousPhase === message.phase) return;
      const last = this.phases.at(-1);
      if (last && last.ended === null) last.ended = time;
      // Each wave prepares its own batches; one row per step reads better than repeats.
      const earlier = this.phases.findIndex(stage => stage.phase === message.phase);
      if (earlier >= 0) this.phases.splice(earlier, 1);
      else if (this.phases.length === 32) this.phases.shift();
      this.phases.push({phase: message.phase, started: time, ended: null});
    } else if (message.event === 'batch_started') {
      this.preparing = null;
      this.paceFrom ??= { time, done: this.done };
      const last = this.phases.at(-1);
      if (last && last.ended === null) last.ended = time;
    } else if (message.event === 'job') {
      this.controlId = message.control_id;
      this.ceiling = this.#ceilingKept = message.job.max_concurrent;
    }
    // A snapshot of the last 200 native events, in arrival order. Per-file
    // progress may precede the plan because the engine prepares each file first.
    this.log.push({ sequence: ++this.#sequence, time, message: metadata(message) });
    if (this.log.length > 200) this.log.shift();
    switch (message.event) {
      case 'plan':
        this.total = message.total;
        break;
      case 'progress': {
        const previous = this.files.get(message.file);
        this.done += message.done - (previous?.done ?? 0);
        this.files.set(message.file, { done: message.done, total: message.total });
        break;
      }
      case 'batch_started':
      case 'batch_finished':
        this.workers.accept(message, time);
        break;
      case 'entry_failed':
        this.failures++;
        break;
      case 'usage':
        this.usage = message.usage;
        break;
      case 'paused':
        this.pause = message.pause;
        break;
      case 'model_switched':
        this.switched = { ...this.switched, [message.role]: message.to };
        break;
      case 'remote_batches':
        this.remote = message.batches > 0 ? { batches: message.batches, since: message.since_ms } : null;
        break;
    }
  }

  finish(result?: RunResult, error?: string): void {
    this.result = result ?? null;
    if (result) this.usage = result.stats.usage;
    if (result) this.ceiling = this.#ceilingKept = result.job.max_concurrent;
    this.error = error ?? null;
    this.ended = Date.now();
    const state = result?.job.state;
    this.workers.end(state === 'cancelled' || state === 'paused' ? state : this.pause ? 'paused' : 'interrupted', this.ended);
    this.signal = null;
    this.budgetWait = false;
    this.submitWait = null;
    this.throttle = null;
    const last = this.phases.at(-1);
    if (last && last.ended === null) Object.assign(last, { ended: this.ended, stopped: state !== 'completed' });
    // A completed job can still fail to save or publish its files.
    if (result?.export_error) this.#stop('export');
    if (result?.publication_error) this.#stop('publish');
    this.preparing = null;
  }

  /** Ask the live run for another ceiling. Changes go out in order, so the
   * last one wins; a refused one puts back what the run last accepted. */
  async setCeiling(client: DesktopClient, limit: number): Promise<void> {
    const id = this.controlId;
    if (!id || this.ended !== null || limit === this.ceiling) return;
    this.ceiling = limit;
    this.ceilingError = null;
    const sent = this.#ceilingSent.then(() => client.call('set_job_concurrency', { id, limit }));
    this.#ceilingSent = sent.catch(() => {});
    try {
      await sent;
      this.#ceilingKept = limit;
    } catch (error) {
      if (this.ceiling === limit) this.ceiling = this.#ceilingKept;
      this.ceilingError = errorDetail(error);
    }
  }

  #stop(phase: PrepPhase): void {
    const stage = this.phases.findLast(stage => stage.phase === phase);
    if (stage) stage.stopped = true;
  }
}
