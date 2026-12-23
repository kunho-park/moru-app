import type { Copy, Key } from './copy';
import { errorDetail, signInCause, type DesktopClient, type Model, type SignInCause } from './ipc';
import type { Notice } from './state.svelte';

export type SignInAction = 'login' | 'cancel' | 'logout' | 'find';
/** Where an account stands, whichever sign-in it came by. */
export type SignInStatus = 'unavailable' | 'not_installed' | 'too_old' | 'signed_out' | 'signing_in' | 'needs_consent' | 'expired' | 'connected';
/** `detail`: the app's own words, for the raw text beside the cause. */
export type SignInProblem = { cause: SignInCause; detail: string };
export type List<T> = { state: 'idle' | 'loading' } | { state: 'error'; problem: SignInProblem } | { state: 'ready'; items: T[] };
type Attempt = { id: string; owner: symbol };

/** Each cause, with the way out, in the person's language. */
export const signInText = {
  denied: 'signInDenied', 'timed-out': 'signInTimedOut', cancelled: 'signInCancelled', browser: 'signInNoBrowser', 'in-use': 'signInInUse',
  keychain: 'signInKeychain', storage: 'signInStorage', network: 'signInNetwork', unverified: 'signInUnverified', clock: 'signInClock',
  'not-eligible': 'signInNotEligible', model: 'signInModel', 'wrong-account': 'signInWrongAccount', expired: 'signInExpired',
  consent: 'signInConsent', changed: 'signInChanged', busy: 'signInBusy', unrevoked: 'signInUnrevoked',
  'not-installed': 'signInNotInstalled', 'too-old': 'signInTooOld', failed: 'chatGptSignInError',
} satisfies Record<SignInCause, Key>;

/** The account's cause `error` names, in the person's language. */
export function accountCause(text: Copy, error: unknown): string | null {
  const cause = signInCause(error);
  return cause && text[signInText[cause]];
}

/** `problem` as a notice: its cause, or `title` when it names none. */
export function signInNotice(text: Copy, title: Key, { cause, detail }: SignInProblem): Notice {
  return { title, cause: cause === 'failed' ? undefined : text[signInText[cause]], detail: detail || undefined };
}

const requestTimeout = 20_000;
/** A request the window stopped waiting for. */
const late = Symbol('late');

function within<T>(request: Promise<T>, signal: AbortSignal, ms = requestTimeout): Promise<T> {
  let timer: number | undefined;
  let abandon: (() => void) | undefined;
  const deadline = new Promise<never>((_, reject) => {
    abandon = () => reject(new Error('Desktop request ended.'));
    if (signal.aborted) abandon();
    else {
      timer = window.setTimeout(() => reject(late), ms);
      signal.addEventListener('abort', abandon, { once: true });
    }
  });
  return Promise.race([request, deadline]).finally(() => {
    window.clearTimeout(timer);
    if (abandon) signal.removeEventListener('abort', abandon);
  });
}

function problemOf(error: unknown, whenLate: SignInCause = 'failed'): SignInProblem {
  if (error === late) return { cause: whenLate, detail: '' };
  return { cause: signInCause(error) ?? 'failed', detail: errorDetail(error) };
}

/** What to say went wrong when no cause does. */
export type SignInTitles = { login: Key; change: Key; account: Key; models: Key };

/** One way of signing in to a plan, as a window follows it. */
export abstract class SignIn<Answer> {
  abstract readonly provider: string;
  /** Whose account it is, as the person knows it. */
  abstract readonly label: string | null;
  protected readonly titles: SignInTitles = {
    login: 'chatGptSignInError', change: 'chatGptActionError', account: 'chatGptAccountError', models: 'chatGptModelsError',
  };
  /** How long to wait for a sign-in; the app ends its own wait first. */
  protected abstract readonly patience: number;
  account = $state<SignInStatus | null>(null);
  action = $state<SignInAction | null>(null);
  /** What went wrong with the last sign-in, cancel or sign-out. */
  actionError = $state.raw<(SignInProblem & { action: SignInAction }) | null>(null);
  /** Why the account could not be read. */
  accountError = $state.raw<SignInProblem | null>(null);
  /** How the last sign-in ended without an account, `cancelled` included. */
  ended = $state<SignInCause | null>(null);
  catalog = $state.raw<List<Model>>({ state: 'idle' });
  models = $derived(this.account === 'connected' && !this.action && this.catalog.state === 'ready' ? this.catalog.items : null);
  /** What stands between the person and the plan's models, with the title to say it under. */
  problem = $derived.by((): (SignInProblem & { title: Key }) | null => {
    if (this.actionError) return { ...this.actionError, title: this.actionError.action === 'login' ? this.titles.login : this.titles.change };
    if (this.accountError) return { ...this.accountError, title: this.titles.account };
    return this.catalog.state === 'error' ? { ...this.catalog.problem, title: this.titles.models } : null;
  });
  #attempt = $state.raw<Attempt | null>(null);
  #scope = new AbortController();
  #poll: number | undefined;
  #pollUntil = 0;

  constructor(protected readonly client: DesktopClient) {
    if (client.kind !== 'native') this.account = 'unavailable';
  }

  protected abstract read(): Promise<Answer>;
  protected abstract stop(attemptId: string): Promise<Answer>;
  protected abstract leave(): Promise<Answer>;
  /** Keeps what else `answer` says of the account and returns where it stands. */
  protected abstract accept(answer: Answer): SignInStatus;
  /** Forgets what belonged to the account shown before. */
  protected abstract forget(): void;
  /** The account was read and nothing is under way. */
  protected settled(_signal: AbortSignal): void {}

  mount(): () => void {
    void this.refresh();
    return () => {
      const attempt = this.#attempt;
      this.#attempt = null;
      this.action = null;
      this.#advance();
      if (attempt) void this.stop(attempt.id).catch(() => {});
    };
  }

  async refresh(): Promise<void> {
    if (this.client.kind !== 'native' || this.action) return;
    const signal = this.#advance();
    this.account = null;
    this.#clear();
    await this.#read(signal);
  }

  ownsLogin(owner: symbol): boolean { return this.#attempt?.owner === owner; }

  /** Runs one sign-in for `owner`; `live` tells whether it is still the one under way. */
  protected async attempt(owner: symbol, ask: (id: string, live: () => boolean) => Promise<Answer>): Promise<void> {
    const attempt = { id: crypto.randomUUID(), owner };
    const signal = this.#advance();
    this.#attempt = attempt;
    this.#begin('login');
    try {
      const answer = await within(ask(attempt.id, () => !signal.aborted), signal, this.patience);
      if (signal.aborted) return;
      this.#attempt = null;
      this.#settle(signal, answer);
      if (this.account === 'signed_out') this.ended = 'cancelled';
    } catch (error) {
      if (!signal.aborted) await this.#stopLogin(attempt, problemOf(error, 'timed-out'));
    }
  }

  cancelLogin(owner: symbol): void {
    const attempt = this.#attempt;
    if (attempt?.owner === owner) void this.#stopLogin(attempt, null);
  }

  /** Ends an attempt that failed with `problem`, or that the person cancelled. */
  async #stopLogin(attempt: Attempt, problem: SignInProblem | null): Promise<void> {
    this.#attempt = null;
    const signal = this.#advance();
    this.action = 'cancel';
    this.ended = problem?.cause ?? 'cancelled';
    const failed = problem && { action: 'login' as const, ...problem };
    try {
      const answer = await within(this.stop(attempt.id), signal);
      if (signal.aborted) return;
      this.actionError = failed;
      this.#settle(signal, answer);
    } catch (error) {
      if (!signal.aborted) await this.#recheck(signal, failed ?? { action: 'cancel', ...problemOf(error) });
    }
  }

  async logout(): Promise<void> {
    if (this.account !== 'connected' && this.account !== 'needs_consent' && this.account !== 'expired') return;
    await this.change('logout', () => this.leave());
  }

  /** Runs `ask`, whose answer is the account from then on. */
  protected async change(action: 'logout' | 'find', ask: () => Promise<Answer>, ms?: number): Promise<void> {
    if (this.action) return;
    const signal = this.#advance();
    this.#begin(action);
    try {
      const answer = await within(ask(), signal, ms);
      if (!signal.aborted) this.#settle(signal, answer);
    } catch (error) {
      if (!signal.aborted) await this.#recheck(signal, { action, ...problemOf(error) });
    }
  }

  #clear(): void {
    this.actionError = null;
    this.accountError = null;
    this.ended = null;
    this.catalog = { state: 'idle' };
    this.forget();
  }

  #begin(action: SignInAction): void {
    this.action = action;
    this.#clear();
  }

  #settle(signal: AbortSignal, answer: Answer): void {
    this.action = null;
    this.account = this.accept(answer);
    this.#afterRead(signal);
  }

  async #recheck(signal: AbortSignal, problem: SignInProblem & { action: SignInAction }): Promise<void> {
    this.action = null;
    this.account = null;
    this.actionError = problem;
    await this.#read(signal);
  }

  #advance(): AbortSignal {
    window.clearTimeout(this.#poll);
    this.#scope.abort();
    this.#scope = new AbortController();
    this.#pollUntil = performance.now() + this.patience;
    return this.#scope.signal;
  }

  #schedule(signal: AbortSignal): void {
    this.#poll = window.setTimeout(() => { void this.#read(signal); }, 750);
  }

  async #read(signal: AbortSignal): Promise<void> {
    if (signal.aborted) return;
    try {
      const answer = await within(this.read(), signal);
      if (signal.aborted) return;
      this.account = this.accept(answer);
      this.accountError = null;
      if (this.account !== 'connected') this.catalog = { state: 'idle' };
    } catch (error) {
      if (signal.aborted) return;
      this.account = null;
      this.accountError = problemOf(error);
      this.catalog = { state: 'idle' };
    }
    this.#afterRead(signal);
  }

  #afterRead(signal: AbortSignal): void {
    if (this.account === 'signing_in') {
      if (performance.now() < this.#pollUntil) this.#schedule(signal);
      else {
        this.account = null;
        this.accountError = problemOf(late, 'timed-out');
      }
      return;
    }
    if (this.action || !this.account || this.account === 'unavailable') return;
    this.settled(signal);
    if (this.account === 'connected' && this.catalog.state === 'idle') void this.#listModels(signal);
  }

  async #listModels(signal: AbortSignal): Promise<void> {
    this.catalog = { state: 'loading' };
    const catalog = await this.list(signal, this.client.call('model_catalog', { provider: this.provider, query: '' }));
    if (!catalog) return;
    this.catalog = catalog;
    // The refusal may have changed where the account stands.
    if (catalog.state === 'error') await this.#read(signal);
  }

  /** What `request` answers as a list; null when nobody waits for it any more. */
  protected async list<T>(signal: AbortSignal, request: Promise<T[]>): Promise<List<T> | null> {
    try {
      const items = await within(request, signal);
      return signal.aborted ? null : { state: 'ready', items };
    } catch (error) {
      return signal.aborted ? null : { state: 'error', problem: problemOf(error) };
    }
  }
}
