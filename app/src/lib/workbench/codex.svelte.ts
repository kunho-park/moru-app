import type { CodexAccount, CodexStep } from './ipc';
import { codexProvider } from './providers';
import { SignIn, type SignInStatus } from './signIn.svelte';

/** ChatGPT by the sign-in Codex uses. */
export class CodexConnection extends SignIn<CodexAccount> {
  readonly provider = codexProvider;
  // A code stays good for a quarter of an hour.
  protected readonly patience = 18 * 60_000;
  email = $state<string | null>(null);
  /** The plan as ChatGPT names it, such as `plus`. */
  plan = $state<string | null>(null);
  /** The renewed sign-in could not be kept: it ends with the app. */
  unsaved = $state(false);
  label = $derived([this.email, this.plan && this.plan.charAt(0).toUpperCase() + this.plan.slice(1)].filter(Boolean).join(' · ') || null);
  /** While signing in: what the person does next. */
  step = $state.raw<CodexStep | null>(null);
  /** The code to enter and where, once the sign-in goes that way. */
  code = $derived(this.step?.step === 'device' ? this.step : null);

  /** Signed in already, another account takes this one's place once it is through. */
  async login(owner: symbol, args: { device?: boolean } = {}): Promise<void> {
    if (this.action || !this.account || this.account === 'unavailable' || this.account === 'signing_in') return;
    await this.attempt(owner, (attemptId, live) =>
      this.client.call('codex_login', { ...args, attemptId }, (step) => { if (live()) this.step = step; }));
    this.step = null;
  }

  protected read() { return this.client.call('codex_account', {}); }
  protected stop(attemptId: string) { return this.client.call('codex_cancel', { attemptId }); }
  protected leave() { return this.client.call('codex_logout', {}); }
  protected accept(answer: CodexAccount): SignInStatus {
    this.email = answer.email;
    this.plan = answer.plan;
    this.unsaved = answer.unsaved;
    return answer.state;
  }
  protected forget(): void {
    this.email = null;
    this.plan = null;
    this.unsaved = false;
    this.step = null;
  }
}
