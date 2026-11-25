import type { ChatGptAccount, ChatGptProfile, DesktopClient, Model } from './ipc';
import { chatgptProvider } from './providers';

type Action = 'chatgpt_login' | 'chatgpt_cancel' | 'chatgpt_logout';
type LoginArgs = { profile?: string; newAccount?: boolean };
type List<T> = { state: 'idle' | 'loading' | 'error' } | { state: 'ready'; items: T[] };

export class ChatGptConnection {
  account = $state<ChatGptAccount | null>(null);
  action = $state<Action | null>(null);
  actionError = $state<Action | null>(null);
  accountError = $state(false);
  catalog = $state.raw<List<Model>>({ state: 'idle' });
  profiles = $state.raw<List<ChatGptProfile>>({ state: 'idle' });
  activeProfile = $derived(this.profiles.state === 'ready' ? this.profiles.items.find((profile) => profile.active) : undefined);
  models = $derived(this.account === 'connected' && !this.action && this.catalog.state === 'ready' ? this.catalog.items : null);
  #revision = 0;
  #poll: number | undefined;

  constructor(private readonly client: DesktopClient) {
    if (client.kind !== 'native') this.account = 'unavailable';
  }

  mount(): () => void {
    void this.refresh();
    return () => { this.#advance(); };
  }

  async refresh(): Promise<void> {
    if (this.client.kind !== 'native' || this.action) return;
    const revision = this.#advance();
    this.account = null;
    this.accountError = false;
    this.actionError = null;
    this.catalog = { state: 'idle' };
    this.profiles = { state: 'idle' };
    await this.#read(revision);
  }

  async change(action: Action, args: LoginArgs = {}): Promise<void> {
    if (action === 'chatgpt_login' && (this.action || (this.account !== 'signed_out' && this.account !== 'needs_consent' &&
      !(this.account === 'connected' && (args.profile || args.newAccount))))) return;
    if (action === 'chatgpt_cancel' && (this.account !== 'signing_in' || (this.action && this.action !== 'chatgpt_login'))) return;
    if (action === 'chatgpt_logout' && (this.action || (this.account !== 'connected' && this.account !== 'needs_consent'))) return;
    const revision = this.#advance();
    this.action = action;
    this.actionError = null;
    this.accountError = false;
    this.catalog = { state: 'idle' };
    this.profiles = { state: 'idle' };
    if (action === 'chatgpt_login') this.#schedule(revision);

    let account: ChatGptAccount | null = null;
    try {
      account = action === 'chatgpt_login' ? await this.client.call(action, args) : await this.client.call(action, {});
    } catch { /* Recheck after failure or timeout. */ }
    if (revision !== this.#revision) return;
    const settled = this.#advance();
    this.action = null;
    if (account) {
      this.account = account;
      this.#afterRead(settled);
    } else {
      this.account = null;
      this.actionError = action;
      await this.#read(settled);
    }
  }

  #advance(): number {
    window.clearTimeout(this.#poll);
    return ++this.#revision;
  }

  #schedule(revision: number): void {
    this.#poll = window.setTimeout(() => { void this.#read(revision); }, 750);
  }

  async #read(revision: number): Promise<void> {
    try {
      const account = await this.client.call('chatgpt_account', {});
      if (revision !== this.#revision) return;
      this.account = account;
      this.accountError = false;
      if (account !== 'connected') this.catalog = { state: 'idle' };
    } catch {
      if (revision !== this.#revision) return;
      this.account = null;
      this.accountError = true;
      this.catalog = { state: 'idle' };
    }
    this.#afterRead(revision);
  }

  #afterRead(revision: number): void {
    if (this.action === 'chatgpt_login' || this.account === 'signing_in') {
      this.#schedule(revision);
      return;
    }
    if (this.action || !this.account || this.account === 'unavailable') return;
    if (this.profiles.state === 'idle') void this.#listProfiles(revision);
    if (this.account === 'connected' && this.catalog.state === 'idle') void this.#listModels(revision);
  }

  async #listModels(revision: number): Promise<void> {
    this.catalog = { state: 'loading' };
    try {
      const models = await this.client.call('model_catalog', { provider: chatgptProvider, query: '' });
      if (revision === this.#revision) this.catalog = { state: 'ready', items: models };
    } catch {
      if (revision !== this.#revision) return;
      this.catalog = { state: 'error' };
      await this.#read(revision);
    }
  }

  async #listProfiles(revision: number): Promise<void> {
    this.profiles = { state: 'loading' };
    try {
      const profiles = await this.client.call('chatgpt_profiles', {});
      if (revision === this.#revision) this.profiles = { state: 'ready', items: profiles };
    } catch {
      if (revision === this.#revision) this.profiles = { state: 'error' };
    }
  }
}
