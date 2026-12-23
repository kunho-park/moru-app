import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import type { DesktopClient, Model } from './ipc';
import { errorDetail, isClaudeToken } from './ipc';
import { isAccount } from './providers';

export const defaultPorts: Record<string, number> = { ollama: 11434, 'lm-studio': 1234, vllm: 8000, 'llama.cpp': 8080, litellm: 4000 };
export type Probe = { state: 'checking' | 'unknown' | 'unreachable' } | { state: 'ready'; models: Model[] };

/** Bound UI waits even if the desktop bridge disappears after accepting a command. */
export async function setupRequest<T>(request: Promise<T>, signal: AbortSignal, milliseconds: number): Promise<T> {
  let timer: number | undefined;
  let end: (() => void) | undefined;
  try {
    return await Promise.race([request, new Promise<never>((_, reject) => {
      end = () => reject(new Error('Setup request ended before confirmation.'));
      if (signal.aborted) end();
      else {
        signal.addEventListener('abort', end, { once: true });
        timer = window.setTimeout(end, milliseconds);
      }
    })]);
  } finally {
    window.clearTimeout(timer);
    if (end) signal.removeEventListener('abort', end);
  }
}

export class SetupCatalog {
  readonly states = new SvelteMap<string, Probe>();
  /** Providers whose API key this setup saved, for every step that shows the key's state. */
  readonly keys = new SvelteSet<string>();
  readonly #scope = new AbortController();
  constructor(private readonly client: DesktopClient) {}

  close() { this.#scope.abort(); }

  /** Saves `provider`'s key; `uncertain` when the key store has not confirmed it in time, `token` when it is a Claude
   * sign-in's. */
  async saveKey(provider: string, key: string): Promise<'saved' | 'error' | 'token' | 'uncertain'> {
    // A confirmation after the wait still marks the key saved.
    const saved = this.client.call('set_provider_key', { provider, key }).then(
      () => { this.keys.add(provider); return 'saved' as const; },
      (error) => isClaudeToken(error) ? 'token' as const : 'error' as const,
    );
    try { return await setupRequest(saved, this.#scope.signal, 20_000); }
    catch { return 'uncertain'; }
  }

  async load(provider: string, refresh = false) {
    if (isAccount(provider) || this.#scope.signal.aborted) return;
    const last = this.states.get(provider);
    if (last && (!refresh || last.state === 'checking')) return;
    this.states.set(provider, { state: 'checking' });
    try {
      const models = await setupRequest(this.client.call('model_catalog', { provider, query: '' }), this.#scope.signal, 8000);
      if (!this.#scope.signal.aborted) this.states.set(provider, { state: 'ready', models });
    } catch (error) {
      if (!this.#scope.signal.aborted) this.states.set(provider, {
        state: errorDetail(error).includes('Could not reach the local model server') ? 'unreachable' : 'unknown',
      });
    }
  }
}
