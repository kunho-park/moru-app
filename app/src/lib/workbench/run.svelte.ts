import { SvelteMap } from 'svelte/reactivity';
import type { JobEvent, Pause, RunResult, Usage } from './ipc';

export class JobRun {
  readonly started = Date.now();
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
  readonly batches = new SvelteMap<number, { file: string; key: string; entries: number; started: number }>();
  log = $state<{ sequence: number; time: number; message: Exclude<JobEvent, { event: 'entry_done' }> }[]>([]);
  #sequence = 0;

  accept(message: JobEvent): void {
    if (message.event === 'entry_done') return;
    const time = Date.now();
    // A snapshot of the last 200 native events, in arrival order. Per-file
    // progress may precede the plan because the engine prepares each file first.
    this.log.push({ sequence: ++this.#sequence, time, message });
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
        this.batches.set(message.request_id, { ...message, started: time });
        break;
      case 'batch_finished':
        this.batches.delete(message.request_id);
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
    this.batches.clear();
    this.signal = null;
  }
}
