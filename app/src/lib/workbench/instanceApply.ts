import { SvelteMap } from 'svelte/reactivity';
import { errorDetail, type ApplyOutcome, type ApplyState, type DesktopClient, type UndoOutcome, type Withheld } from './ipc';

/** One job's 「인스턴스에 바로 적용」 as the export window and the completion card show it. */
export type ApplyEntry = {
  state: ApplyState | null;
  loading: boolean;
  /** What runs now. */
  busy: 'apply' | 'undo' | null;
  /** Waiting for the person to say the game is closed before this. */
  ask: 'apply' | 'undo' | null;
  error: string | null;
  /** After an undo: files changed since applying, left as they are. */
  kept: number | null;
  /** After an apply: what the instance goes without. */
  withheld: Withheld | null;
};

const idle: ApplyEntry = { state: null, loading: false, busy: null, ask: null, error: null, kept: null, withheld: null };

type Serial = <T>(id: string, task: () => Promise<T>) => Promise<T>;
/** Told when a job's translation went into its instance or came out. */
type Changed = (id: string, applied: boolean) => void;

/** Applying jobs to their instances. Apply and undo take the job's turn like
 * every other command that holds the job; only the person's own answer ever
 * says the game is closed. */
export class InstanceApplies {
  readonly #client: DesktopClient;
  readonly #serial: Serial;
  readonly #changed: Changed;
  #entries = new SvelteMap<string, ApplyEntry>();

  constructor(client: DesktopClient, serial: Serial, changed: Changed) {
    this.#client = client;
    this.#serial = serial;
    this.#changed = changed;
  }

  get(id: string): ApplyEntry {
    return this.#entries.get(id) ?? idle;
  }

  #patch(id: string, patch: Partial<ApplyEntry>): void {
    this.#entries.set(id, { ...this.get(id), ...patch });
  }

  /** Read the job's state again, the game included. */
  async load(id: string): Promise<void> {
    const entry = this.get(id);
    if (entry.loading || entry.busy) return;
    this.#patch(id, { loading: true });
    try {
      this.#patch(id, { state: await this.#client.call('apply_state', { id }), loading: false });
    } catch (error) {
      this.#patch(id, { loading: false, error: errorDetail(error) });
    }
  }

  /** `gameClosed`: the person answered 「게임을 닫았나요?」 for this apply. */
  apply(id: string, options: { language: boolean; gameClosed?: boolean }): Promise<ApplyOutcome | null> {
    return this.#run(id, 'apply', () => this.#client.call('apply_to_instance', {
      id, gameClosed: options.gameClosed ?? false, language: options.language,
    }));
  }

  undo(id: string, options: { gameClosed?: boolean } = {}): Promise<UndoOutcome | null> {
    return this.#run(id, 'undo', () => this.#client.call('undo_apply', { id, gameClosed: options.gameClosed ?? false }));
  }

  async #run<T extends ApplyOutcome | UndoOutcome>(id: string, action: 'apply' | 'undo', call: () => Promise<T>): Promise<T | null> {
    if (this.get(id).busy) return null;
    this.#patch(id, { busy: action, ask: null, error: null, kept: null, withheld: null });
    let outcome: T;
    try {
      outcome = await this.#serial(id, call);
    } catch (error) {
      this.#patch(id, { busy: null, error: errorDetail(error) });
      return null;
    }
    this.#patch(id, {
      busy: null,
      ask: outcome.status === 'unknown' ? action : null,
      kept: outcome.status === 'undone' ? outcome.kept : null,
      withheld: outcome.status === 'applied' ? outcome.withheld : null,
    });
    if (outcome.status === 'applied' || outcome.status === 'undone') this.#changed(id, outcome.status === 'applied');
    // Read back what the instance holds now, and whether the game runs there.
    if (outcome.status !== 'unknown') await this.load(id);
    return outcome;
  }

  /** The person did not say the game is closed. */
  dismiss(id: string): void {
    if (this.get(id).ask) this.#patch(id, { ask: null });
  }

  /** Reviewed rows changed: what was applied shows the older translation. */
  reviewed(id: string): void {
    const state = this.get(id).state;
    if (state?.applied && !state.applied.behind) this.#patch(id, { state: { ...state, applied: { ...state.applied, behind: true } } });
  }

  forget(id: string): void {
    this.#entries.delete(id);
  }
}
