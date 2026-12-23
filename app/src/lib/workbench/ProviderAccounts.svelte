<script lang="ts">
  import { ArrowUpRight } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { accountCopy } from './accountCopy';
  import { ChatGptConnection } from './chatgpt.svelte';
  import { CodexConnection } from './codex.svelte';
  import type { Key } from './copy';
  import Notice from './Notice.svelte';
  import { providerName } from './providers';
  import { signInNotice, type SignInStatus } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, plan, owner, active, onPick, onCodex, disabled = false }: {
    wb: WorkbenchState;
    plan: ChatGptConnection | CodexConnection;
    /** Whose sign-ins these are: the cards of one page share it. */
    owner: symbol;
    active: boolean;
    /** The picker shows this sign-in's models. */
    onPick: () => void;
    /** Codex's sign-in in place of this one. */
    onCodex: () => void;
    disabled?: boolean;
  } = $props();
  const statusLabels = {
    signed_out: 'signedOut', signing_in: 'signInWait', connected: 'chatGptConnected',
    needs_consent: 'chatGptNeedsConsent', expired: 'codexExpired', unavailable: 'chatGptUnavailable',
    // Only a sign-in that is a program's of its own can miss it.
    not_installed: 'chatGptUnavailable', too_old: 'chatGptUnavailable',
  } satisfies Record<SignInStatus, Key>;
  let moveFocusToCancel = false;
  let copy = $derived(accountCopy(wb.locale));
  let chatgpt = $derived(plan instanceof ChatGptConnection ? plan : null);
  let codex = $derived(plan instanceof CodexConnection ? plan : null);
  let code = $derived(codex?.code ?? null);
  let ownsLogin = $derived(plan.ownsLogin(owner));
  let waiting = $derived(!!plan.action || plan.account === 'signing_in');
  let signedOut = $derived(plan.account === 'signed_out' || plan.account === 'needs_consent' || plan.account === 'expired');
  let status = $derived(ownsLogin ? (code ? wb.text.codexEnterCode : copy.chatGptBrowser)
    : plan.action === 'cancel' ? copy.chatGptCancelling
    : plan.action === 'logout' ? copy.signingOut
    : waiting ? copy.chatGptPending
    : plan.account ? wb.text[statusLabels[plan.account]]
    : wb.text[plan.accountError ? 'chatGptAccountError' : 'chatGptChecking']);
  let problem = $derived(plan.problem && signInNotice(wb.text, plan.problem.title, plan.problem));
  let canOpenPage = $derived(wb.client.kind === 'native' && !disabled);
  let profiles = $derived(chatgpt?.profiles.state === 'ready' ? chatgpt.profiles.items : []);
  let otherProfiles = $derived(profiles.filter((profile) => !profile.active));
  let opening = $state(false);
  let pageError = $state(false);

  onDestroy(() => plan.cancelLogin(owner));
  $effect(() => {
    const connection = plan;
    if (active) return () => connection.cancelLogin(owner);
  });

  function login(event: MouseEvent, start: () => Promise<void>) {
    moveFocusToCancel = document.activeElement === event.currentTarget;
    onPick();
    void start();
  }

  function focusCancel(button: HTMLButtonElement) {
    if (moveFocusToCancel && document.activeElement === document.body) button.focus();
    moveFocusToCancel = false;
  }

  async function open(page: 'chatgpt_usage' | 'codex_device') {
    if (!canOpenPage || opening) return;
    opening = true;
    pageError = false;
    try { await wb.client.call('open_provider_page', { page }); }
    catch { pageError = true; }
    finally { opening = false; }
  }
</script>

<section class={['record-card stack', { active }]} aria-label={providerName(plan.provider)} aria-current={active || undefined}>
  <div class="actions justify-between">
    <strong>{providerName(plan.provider)}</strong>
    <span class={[plan.account === 'unavailable' ? 'factline' : 'badge', { good: plan.account === 'connected' && !plan.action }]} role="status">
      <span>{status}{#if plan.label}{' · '}<bdi>{plan.label}</bdi>{/if}</span>
    </span>
  </div>
  {#if ownsLogin && code}<p class="factline">{wb.text.codexCode} · <strong class="mono">{code.code}</strong></p>{/if}
  <div class="actions">
    {#if ownsLogin}
      {#if code}
        <button class="control primary" type="button" disabled={!canOpenPage || opening} onclick={() => open('codex_device')}>
          {wb.text.codexOpenPage}<ArrowUpRight size={14} strokeWidth={1.5} />
        </button>
      {/if}
      <button class="control" type="button" {@attach focusCancel} onclick={() => plan.cancelLogin(owner)}>{wb.text.chatGptCancel}</button>
    {:else if !waiting && signedOut && chatgpt}
      <button class="control" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event, () => chatgpt.login(owner))}>
        {wb.text.chatGptSignIn}
      </button>
    {:else if !waiting && signedOut && codex}
      <button class="control" type="button" disabled={disabled} onclick={(event) => login(event, () => codex.login(owner))}>{wb.text.codexSignIn}</button>
      <button class="control quiet" type="button" disabled={disabled} onclick={(event) => login(event, () => codex.login(owner, { device: true }))}>{wb.text.codexDevice}</button>
    {:else if !waiting && plan.account === 'connected' && !active}
      <button class="control" type="button" disabled={disabled} onclick={onPick}>{wb.text.chatGptModels}</button>
    {/if}
    {#if chatgpt?.offerCodex}
      <button class="control quiet" type="button" disabled={disabled} onclick={onCodex}>{wb.text.codexInstead}</button>
    {/if}
    {#if !waiting && (plan.account === 'connected' || plan.account === 'needs_consent' || plan.account === 'expired')}
      <button class="control quiet" type="button" disabled={!canOpenPage || opening} onclick={() => open('chatgpt_usage')}>
        {wb.text.chatGptManage}<ArrowUpRight size={14} strokeWidth={1.5} />
      </button>
      <button class="control quiet" type="button" disabled={disabled} onclick={() => plan.logout()}>
        {wb.text.chatGptSignOut}
      </button>
    {/if}
    {#if !waiting && chatgpt && profiles.length}
      <button class="control quiet" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event, () => chatgpt.login(owner, { newAccount: true }))}>
        {wb.text.chatGptAdd}
      </button>
    {:else if !waiting && codex?.account === 'connected'}
      <button class="control quiet" type="button" disabled={disabled} onclick={(event) => login(event, () => codex.login(owner))}>{wb.text.codexSwitch}</button>
    {/if}
  </div>
  {#if !waiting && chatgpt && otherProfiles.length}
    <details class="detail-text">
      <summary>{wb.text.chatGptProfiles}</summary>
      <div class="actions mt-2">
        {#each otherProfiles as profile (profile.id)}
          <button class="control" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event, () => chatgpt.login(owner, { profile: profile.id }))}>
            <bdi>{profile.label}</bdi>
          </button>
        {/each}
      </div>
    </details>
  {/if}
  {#if codex?.unsaved}<Notice text={wb.text} notice={{ title: 'codexUnsaved' }} />{/if}
  {#if problem}<Notice text={wb.text} notice={problem} />{/if}
  {#if chatgpt?.profiles.state === 'error'}<Notice text={wb.text} notice={signInNotice(wb.text, 'chatGptProfilesError', chatgpt.profiles.problem)} />{/if}
  {#if !plan.action && (plan.account === 'signing_in' || plan.accountError || plan.catalog.state === 'error' || chatgpt?.profiles.state === 'error')}
    <div><button class="control" type="button" disabled={disabled} onclick={() => plan.refresh()}>{wb.text.refresh}</button></div>
  {/if}
  {#if pageError}<Notice text={wb.text} notice={{ title: 'providerPageError' }} />{/if}
</section>

<style>
  .active { border-color: var(--cream); }
</style>
