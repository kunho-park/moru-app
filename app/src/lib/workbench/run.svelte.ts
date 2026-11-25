import { SvelteMap } from 'svelte/reactivity';
import type { JobEvent, Pause, RunResult, Usage } from './ipc';
import { createWorkerTranscript } from './workerTranscript';

// The diagnostic log carries metadata only. Source and reply previews live in
// the smaller, request-correlated transcript and are evicted together.
type LogEvent = Exclude<JobEvent, { event: 'job' | 'paused' | 'batch_started' | 'batch_finished' | 'entry_done' | 'entry_failed' }>
  | { event: 'job' }
  | { event: 'paused'; reason: Pause['reason'] }
  | { event: 'batch_started'; request_id: number; file: string; entries: number }
  | { event: 'batch_finished'; request_id: number }
  | { event: 'entry_failed'; file: string; key: string };

function metadata(message: Exclude<JobEvent, { event: 'entry_done' }>): LogEvent {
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
  usage = $state.raw<Usage | null>(null);
  result = $state.raw<RunResult | null>(null);
  error = $state<string | null>(null);
  signal = $state<'pause' | 'cancel' | null>(null);
  readonly files = new SvelteMap<string, { done: number; total: number }>();
  readonly workers = $state(createWorkerTranscript());
  log = $state<{ sequence: number; time: number; message: LogEvent }[]>([]);
  #sequence = 0;

  accept(message: JobEvent): void {
    if (message.event === 'entry_done') return;
    const time = Date.now();
    this.started ??= time;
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
    }
  }

  finish(result?: RunResult, error?: string): void {
    this.result = result ?? null;
    if (result) this.usage = result.stats.usage;
    this.error = error ?? null;
    this.ended = Date.now();
    const state = result?.job.state;
    this.workers.end(state === 'cancelled' || state === 'paused' ? state : this.pause ? 'paused' : 'interrupted', this.ended);
    this.signal = null;
  }
}
