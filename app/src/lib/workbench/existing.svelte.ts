import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import type { DesktopClient, ExistingTranslation } from './ipc';

/** How long a checked pack's start row waits for moru.gg's answer. */
export const existingGrace = 1500;

const keyOf = (folder: string, target: string) => `${target}\n${folder}`;

/** What moru.gg has of an attached pack, asked once per pack and language
 * alongside its check. Quiet: a lookup that fails shows nothing, and the next
 * check asks again. */
export class ExistingLookup {
  readonly #client: DesktopClient;
  /** Answers by pack and language: the offer, or null when nothing fits. */
  #answers = new SvelteMap<string, ExistingTranslation | null>();
  #asking = new Map<string, Promise<void>>();
  /** Answers that came after their check showed the start row: they show from
   * the next check on, never under the pointer. */
  #late = new SvelteSet<string>();
  /** 그래도 번역, per pack and language. */
  #declined = new SvelteSet<string>();

  constructor(client: DesktopClient) {
    this.#client = client;
  }

  /** Ask moru.gg unless this pack and language were answered or are being asked. */
  ask(folder: string, target: string): void {
    const key = keyOf(folder, target);
    if (this.#answers.has(key) || this.#asking.has(key)) return;
    // An answer asked before `forget` is dropped: it may predate a publication.
    const asked: Promise<void> = this.#client.call('existing_translation', { folder, target })
      .then(found => { if (this.#asking.get(key) === asked) this.#answers.set(key, found); }, () => {})
      .finally(() => { if (this.#asking.get(key) === asked) this.#asking.delete(key); });
    this.#asking.set(key, asked);
  }

  /** Wait at most `grace` ms for an answer a check is waiting on. */
  async settle(folder: string, target: string, grace = existingGrace): Promise<void> {
    const key = keyOf(folder, target);
    const asked = this.#asking.get(key);
    // Executor form: the webview targets ES2023, which has no Promise.withResolvers.
    const late = asked ? await new Promise<boolean>(resolve => {
      const timer = setTimeout(() => resolve(true), grace);
      void asked.then(() => { clearTimeout(timer); resolve(false); });
    }) : false;
    if (late) this.#late.add(key);
    else this.#late.delete(key);
  }

  /** The card for a checked pack: an answer that came in time and was not declined. */
  offer(folder: string | null, target: string): ExistingTranslation | null {
    if (!folder) return null;
    const key = keyOf(folder, target);
    return this.#late.has(key) || this.#declined.has(key) ? null : this.#answers.get(key) ?? null;
  }

  decline(folder: string, target: string): void {
    this.#declined.add(keyOf(folder, target));
  }

  /** Ask moru.gg afresh next time, for one language or every one: after this
   * pack was published, or on 새 번역. */
  forget(folder: string, target?: string): void {
    const keys = [...this.#answers.keys(), ...this.#asking.keys(), ...this.#late, ...this.#declined];
    for (const key of keys) {
      // Targets are locale codes, never with a newline: the folder follows the first one.
      const [code, ...path] = key.split('\n');
      if (path.join('\n') !== folder || (target !== undefined && code !== target)) continue;
      this.#answers.delete(key);
      this.#asking.delete(key);
      this.#late.delete(key);
      this.#declined.delete(key);
    }
  }

  /** 받기: the translation's page on moru.gg. */
  open(found: ExistingTranslation): Promise<null> {
    return this.#client.call('open_existing', { packId: found.pack_id, url: found.url });
  }
}
