import { errorDetail, type DesktopClient, type TermCandidates, type TermMessage } from './ipc';
import type { JobRun } from './run.svelte';
import { candidatesByTerm, mergeTerms, questionTerms, termThread } from './termDesk';

/** One job's term conversation: its saved record, then what its run in this
 * window heard. A resumed run gets a new record, so nothing in between is lost. */
export class TermRecord {
  #saved = $state.raw<TermMessage[]>([]);
  state = $state<'idle' | 'loading' | 'ready' | 'error'>('idle');
  problem = $state<string | null>(null);
  messages = $derived.by(() => mergeTerms(this.#saved, this.run?.terms ?? []));
  thread = $derived(termThread(this.messages));
  /** Open questions can still get an answer only while the run translates. */
  live = $derived.by(() => this.run !== null && this.run.ended === null);
  /** The live run's open questions; older ones stay unanswered for good. */
  waiting = $derived(this.live ? this.thread.open.filter(question => question.id >= (this.run?.termsFrom ?? Infinity)) : []);
  unanswered = $derived(this.thread.open.length - this.waiting.length);
  /** moru.gg's contested candidates by lowercased question term: evidence to
   * show, never applied or sent to a model. */
  candidates = $state.raw<ReadonlyMap<string, TermCandidates[]>>(new Map());
  #asked = new Set<string>();
  #lookups = 0;

  constructor(readonly client: DesktopClient, readonly id: string | null, readonly run: JobRun | null) {}

  async load(): Promise<void> {
    if (!this.id || this.state === 'loading') return;
    this.state = 'loading';
    this.problem = null;
    try {
      this.#saved = await this.client.call('job_term_messages', { id: this.id });
      this.state = 'ready';
    } catch (error) {
      this.problem = errorDetail(error);
      this.state = 'error';
    }
  }

  /** One lookup once questions with new terms arrive. A failed lookup shows
   * nothing; the native side asks again with the next new term. */
  async lookUp(): Promise<void> {
    if (!this.id) return;
    const terms = questionTerms(this.messages);
    if (terms.every(term => this.#asked.has(term.trim().toLowerCase()))) return;
    for (const term of terms) this.#asked.add(term.trim().toLowerCase());
    const turn = ++this.#lookups;
    try {
      const found = await this.client.call('term_candidates', { id: this.id, terms });
      // A later lookup asked about every term this one did.
      if (turn === this.#lookups) this.candidates = candidatesByTerm(found);
    } catch {
      // Offline or a job that is gone: no evidence, nothing else changes.
    }
  }
}
