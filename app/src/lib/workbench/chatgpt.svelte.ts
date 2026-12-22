import type { ChatGptAccount, ChatGptProfile, SignInCause } from './ipc';
import { chatgptProvider } from './providers';
import { SignIn, type List, type SignInStatus } from './signIn.svelte';

type LoginArgs = { profile?: string; newAccount?: boolean };

/** Ends of this sign-in that Codex's gets past; without a keychain or a network neither goes through. */
const passable: Partial<Record<SignInCause, true>> = {
  denied: true, 'timed-out': true, cancelled: true, browser: true, 'in-use': true, unverified: true, clock: true, 'not-eligible': true, consent: true,
};

/** OpenAI's Sign in with ChatGPT. */
export class ChatGptConnection extends SignIn<ChatGptAccount> {
  readonly provider = chatgptProvider;
  // The native callback waits five minutes, then has bounded exchange and verification.
  protected readonly patience = 6 * 60_000;
  profiles = $state.raw<List<ChatGptProfile>>({ state: 'idle' });
  label = $derived((this.profiles.state === 'ready' && this.profiles.items.find((profile) => profile.active)?.label) || null);
  /** Offer Codex's sign-in, which every plan includes. While the browser is open too: OpenAI's page for a plan or
   * workspace it does not let in never comes back to the app. */
  offerCodex = $derived.by(() => {
    if (this.action === 'login' || (!this.action && this.account === 'needs_consent')) return true;
    const refused = this.catalog.state === 'error' ? this.catalog.problem.cause : this.ended ?? this.accountError?.cause;
    return !!refused && !!passable[refused];
  });

  async login(owner: symbol, args: LoginArgs = {}): Promise<void> {
    if (this.action || (this.account !== 'signed_out' && this.account !== 'needs_consent' &&
      !(this.account === 'connected' && (args.profile || args.newAccount)))) return;
    await this.attempt(owner, (attemptId) => this.client.call('chatgpt_login', { ...args, attemptId }));
  }

  protected read() { return this.client.call('chatgpt_account', {}); }
  protected stop(attemptId: string) { return this.client.call('chatgpt_cancel', { attemptId }); }
  protected leave() { return this.client.call('chatgpt_logout', {}); }
  protected accept(answer: ChatGptAccount): SignInStatus { return answer; }
  protected forget(): void { this.profiles = { state: 'idle' }; }

  protected override settled(signal: AbortSignal): void {
    if (this.profiles.state === 'idle') void this.#listProfiles(signal);
  }

  async #listProfiles(signal: AbortSignal): Promise<void> {
    this.profiles = { state: 'loading' };
    const profiles = await this.list(signal, this.client.call('chatgpt_profiles', {}));
    if (profiles) this.profiles = profiles;
  }
}
