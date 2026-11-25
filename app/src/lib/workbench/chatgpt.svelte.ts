import type { ChatGptAccount, ChatGptProfile, DesktopClient, Model } from './ipc';
import { chatgptProvider } from './providers';

type Action = 'chatgpt_login' | 'chatgpt_cancel' | 'chatgpt_logout';
type LoginArgs = { profile?: string; newAccount?: boolean };
type Attempt = { id: string; owner: symbol };
type List<T> = { state: 'idle' | 'loading' | 'error' } | { state: 'ready'; items: T[] };

const requestTimeout = 20_000;
// The native callback waits five minutes, then has bounded exchange and verification.
const loginTimeout = 6 * 60_000;

function within<T>(request: Promise<T>, signal: AbortSignal, ms = requestTimeout): Promise<T> {
  let timer: number | undefined;
  let abandon: (() => void) | undefined;
  const deadline = new Promise<never>((_, reject) => {
    abandon = () => reject(new Error('Desktop request ended.'));
    if (signal.aborted) abandon();
    else {
      timer = window.setTimeout(abandon, ms);
      signal.addEventListener('abort', abandon, { once: true });
    }
  });
  return Promise.race([request, deadline]).finally(() => {
    window.clearTimeout(timer);
    if (abandon) signal.removeEventListener('abort', abandon);
  });
}

export class ChatGptConnection {
  account = $state<ChatGptAccount | null>(null);
  action = $state<Action | null>(null);
  actionError = $state<Action | null>(null);
  accountError = $state(false);
  catalog = $state.raw<List<Model>>({ state: 'idle' });
  profiles = $state.raw<List<ChatGptProfile>>({ state: 'idle' });
  activeProfile = $derived(this.profiles.state === 'ready' ? this.profiles.items.find((profile) => profile.active) : undefined);
  models = $derived(this.account === 'connected' && !this.action && this.catalog.state === 'ready' ? this.catalog.items : null);
  #attempt = $state.raw<Attempt | null>(null);
  #scope = new AbortController();
  #poll: number | undefined;
  #pollUntil = 0;

  constructor(private readonly client: DesktopClient) {
    if (client.kind !== 'native') this.account = 'unavailable';
  }

  mount(): () => void {
    void this.refresh();
    return () => {
      const attempt = this.#attempt;
      this.#attempt = null;
      this.action = null;
      this.#advance();
      if (attempt) void this.#cancelNative(attempt).catch(() => {});
    };
  }

  async refresh(): Promise<void> {
    if (this.client.kind !== 'native' || this.action) return;
    const signal = this.#advance();
    this.account = null;
    this.accountError = false;
    this.actionError = null;
    this.catalog = { state: 'idle' };
    this.profiles = { state: 'idle' };
    await this.#read(signal);
  }

  ownsLogin(owner: symbol): boolean { return this.#attempt?.owner === owner; }

  async login(owner: symbol, args: LoginArgs = {}): Promise<void> {
    if (this.action || (this.account !== 'signed_out' && this.account !== 'needs_consent' &&
      !(this.account === 'connected' && (args.profile || args.newAccount)))) return;
    const attempt = { id: crypto.randomUUID(), owner };
    const signal = this.#advance();
    this.#attempt = attempt;
    this.#begin('chatgpt_login');
    try {
      const account = await within(this.client.call('chatgpt_login', { ...args, attemptId: attempt.id }), signal, loginTimeout);
      if (signal.aborted) return;
      this.#attempt = null;
      this.#settled(signal, account);
    } catch {
      if (!signal.aborted) await this.#stopLogin(attempt, 'chatgpt_login');
    }
  }

  cancelLogin(owner: symbol): void {
    const attempt = this.#attempt;
    if (attempt?.owner === owner) void this.#stopLogin(attempt);
  }

  async #cancelNative(attempt: Attempt): Promise<ChatGptAccount> {
    return this.client.call('chatgpt_cancel', { attemptId: attempt.id });
  }

  async #stopLogin(attempt: Attempt, error: Action | null = null): Promise<void> {
    this.#attempt = null;
    const signal = this.#advance();
    this.action = 'chatgpt_cancel';
    try {
      const account = await within(this.#cancelNative(attempt), signal);
      if (signal.aborted) return;
      this.actionError = error;
      this.#settled(signal, account);
    } catch {
      if (!signal.aborted) await this.#recheck(signal, error ?? 'chatgpt_cancel');
    }
  }

  async logout(): Promise<void> {
    if (this.action || (this.account !== 'connected' && this.account !== 'needs_consent')) return;
    const signal = this.#advance();
    this.#begin('chatgpt_logout');
    try {
      const account = await within(this.client.call('chatgpt_logout', {}), signal);
      if (!signal.aborted) this.#settled(signal, account);
    } catch {
      if (!signal.aborted) await this.#recheck(signal, 'chatgpt_logout');
    }
  }

  #begin(action: Action): void {
    this.action = action;
    this.actionError = null;
    this.accountError = false;
    this.catalog = { state: 'idle' };
    this.profiles = { state: 'idle' };
  }

  #settled(signal: AbortSignal, account: ChatGptAccount): void {
    this.action = null;
    this.account = account;
    this.#afterRead(signal);
  }

  async #recheck(signal: AbortSignal, action: Action): Promise<void> {
    this.action = null;
    this.account = null;
    this.actionError = action;
    await this.#read(signal);
  }

  #advance(): AbortSignal {
    window.clearTimeout(this.#poll);
    this.#scope.abort();
    this.#scope = new AbortController();
    this.#pollUntil = performance.now() + loginTimeout;
    return this.#scope.signal;
  }

  #schedule(signal: AbortSignal): void {
    this.#poll = window.setTimeout(() => { void this.#read(signal); }, 750);
  }

  async #read(signal: AbortSignal): Promise<void> {
    if (signal.aborted) return;
    try {
      const account = await within(this.client.call('chatgpt_account', {}), signal);
      if (signal.aborted) return;
      this.account = account;
      this.accountError = false;
      if (account !== 'connected') this.catalog = { state: 'idle' };
    } catch {
      if (signal.aborted) return;
      this.account = null;
      this.accountError = true;
      this.catalog = { state: 'idle' };
    }
    this.#afterRead(signal);
  }

  #afterRead(signal: AbortSignal): void {
    if (this.account === 'signing_in') {
      if (performance.now() < this.#pollUntil) this.#schedule(signal);
      else {
        this.account = null;
        this.accountError = true;
      }
      return;
    }
    if (this.action || !this.account || this.account === 'unavailable') return;
    if (this.profiles.state === 'idle') void this.#listProfiles(signal);
    if (this.account === 'connected' && this.catalog.state === 'idle') void this.#listModels(signal);
  }

  async #listModels(signal: AbortSignal): Promise<void> {
    this.catalog = { state: 'loading' };
    try {
      const models = await within(this.client.call('model_catalog', { provider: chatgptProvider, query: '' }), signal);
      if (!signal.aborted) this.catalog = { state: 'ready', items: models };
    } catch {
      if (signal.aborted) return;
      this.catalog = { state: 'error' };
      await this.#read(signal);
    }
  }

  async #listProfiles(signal: AbortSignal): Promise<void> {
    this.profiles = { state: 'loading' };
    try {
      const profiles = await within(this.client.call('chatgpt_profiles', {}), signal);
      if (!signal.aborted) this.profiles = { state: 'ready', items: profiles };
    } catch {
      if (!signal.aborted) this.profiles = { state: 'error' };
    }
  }
}
