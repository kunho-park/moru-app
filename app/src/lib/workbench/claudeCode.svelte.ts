import type { ClaudeAccount } from './ipc';
import { claudeCodeProvider } from './providers';
import { SignIn, type SignInStatus, type SignInTitles } from './signIn.svelte';

/** Claude by the Claude Code on this computer. Its sign-in is its own: moru starts one and never ends one. */
export class ClaudeCodeConnection extends SignIn<ClaudeAccount> {
  readonly provider = claudeCodeProvider;
  // The app waits fourteen minutes for the browser.
  protected readonly patience = 16 * 60_000;
  protected override readonly titles: SignInTitles = {
    login: 'claudeSignInError', change: 'claudeAccountError', account: 'claudeAccountError', models: 'claudeAccountError',
  };
  /** What Claude Code last said of itself. */
  found = $state.raw<ClaudeAccount | null>(null);
  /** Each answer costs money, whoever is signed in. */
  billed = $derived(this.found?.pays === 'usage');
  label = $derived.by(() => {
    if (!this.found) return null;
    const { email, organization, plan } = this.found;
    if (this.billed) return organization ?? email;
    return [email, plan && plan.charAt(0).toUpperCase() + plan.slice(1)].filter(Boolean).join(' · ') || null;
  });

  /** Signed in already, Claude Code changes to the account that signs in now. */
  async login(owner: symbol): Promise<void> {
    if (this.action || (this.account !== 'signed_out' && this.account !== 'connected')) return;
    await this.attempt(owner, (attemptId) => this.client.call('claude_login', { attemptId }));
  }

  /** Looks for Claude Code again, or lets the person point at it. */
  async find(pick = false): Promise<void> {
    await this.change('find', () => this.client.call('claude_choose', { reset: !pick }), 10 * 60_000);
  }

  protected read() { return this.client.call('claude_account', {}); }
  protected stop(attemptId: string) { return this.client.call('claude_cancel', { attemptId }); }
  protected leave() { return this.read(); }
  protected accept(answer: ClaudeAccount): SignInStatus {
    this.found = answer;
    if (answer.state === 'failed') throw new Error(answer.detail ?? '');
    return answer.state === 'ready' ? 'connected' : answer.state;
  }
  protected forget(): void { this.found = null; }
}
