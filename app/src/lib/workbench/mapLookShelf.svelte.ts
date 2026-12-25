import { SvelteMap } from 'svelte/reactivity';
import { errorText, type DesktopClient, type LookDraft, type MapLook } from './ipc';
import { lookDraftSignature, lookErrorKind, lookRowKey } from './mapLooks';

export type LookState = {
  status: 'loading' | 'ready' | 'gone' | 'world-open' | 'busy' | 'error';
  signature: string;
  data: MapLook | null;
  refreshing: boolean;
  error: string | null;
};

type PendingRequest = {
  file: string;
  key: string;
  signature: string;
  texts: LookDraft[];
};

/** Per-job live cache of `map_look` previews.
 * Coalesces rapid keystrokes per row so typing stays live while keeping the last rendered look visible. */
export class MapLookShelf {
  entries = new SvelteMap<string, LookState>();
  #inFlight = new Set<string>();
  #pending = new Map<string, PendingRequest>();
  #seq = new Map<string, number>();

  constructor(readonly client: DesktopClient, readonly id: string) {}

  get(file: string, key: string): LookState | undefined {
    return this.entries.get(lookRowKey(file, key));
  }

  /** Fetch when not yet loaded or when the saved revision or unsaved drafts changed. */
  ensure(file: string, key: string, revision: string, texts: readonly LookDraft[] = []): Promise<void> {
    const idKey = lookRowKey(file, key);
    const signature = lookDraftSignature(revision, texts);
    const current = this.entries.get(idKey);
    if (current && current.signature === signature && !this.#pending.has(idKey)) {
      return Promise.resolve();
    }
    return this.load(file, key, revision, texts);
  }

  /** Request a fresh `map_look`, coalescing keystrokes while a call for the same row is in flight. */
  load(file: string, key: string, revision: string, texts: readonly LookDraft[] = []): Promise<void> {
    const idKey = lookRowKey(file, key);
    const signature = lookDraftSignature(revision, texts);
    const copy = texts.map(item => ({ file: item.file, key: item.key, text: item.text }));
    if (this.#inFlight.has(idKey)) {
      this.#pending.set(idKey, { file, key, signature, texts: copy });
      return Promise.resolve();
    }
    return this.#run(idKey, { file, key, signature, texts: copy }, false);
  }

  clear(): void {
    this.entries.clear();
    this.#pending.clear();
    this.#seq.clear();
  }

  async #run(idKey: string, req: PendingRequest, retriedChanged: boolean): Promise<void> {
    this.#inFlight.add(idKey);
    const seq = (this.#seq.get(idKey) ?? 0) + 1;
    this.#seq.set(idKey, seq);
    const prev = this.entries.get(idKey);
    const keep = prev?.data ?? null;
    this.entries.set(idKey, {
      status: keep ? 'ready' : 'loading',
      signature: req.signature,
      data: keep,
      refreshing: keep !== null,
      error: null,
    });

    try {
      const data = await this.client.call('map_look', {
        id: this.id,
        file: req.file,
        key: req.key,
        texts: req.texts,
      });
      if (this.#seq.get(idKey) === seq) {
        if (!data.places.length) {
          this.entries.set(idKey, { status: 'gone', signature: req.signature, data: null, refreshing: false, error: null });
        } else {
          this.entries.set(idKey, { status: 'ready', signature: req.signature, data, refreshing: false, error: null });
        }
      }
    } catch (err) {
      if (this.#seq.get(idKey) === seq) {
        const detail = errorText(err);
        const kind = lookErrorKind(detail);
        if (kind === 'world-changed' && !retriedChanged) {
          this.#inFlight.delete(idKey);
          return this.#run(idKey, req, true);
        }
        const status = kind === 'world-changed' ? 'error' : kind;
        this.entries.set(idKey, {
          status,
          signature: req.signature,
          data: kind === 'gone' ? null : keep,
          refreshing: false,
          error: detail,
        });
      }
    } finally {
      this.#inFlight.delete(idKey);
    }

    const next = this.#pending.get(idKey);
    if (next) {
      this.#pending.delete(idKey);
      if (next.signature !== this.entries.get(idKey)?.signature) {
        await this.#run(idKey, next, false);
      }
    }
  }
}
