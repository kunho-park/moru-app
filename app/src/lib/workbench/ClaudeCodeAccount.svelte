<script lang="ts">
  import { ArrowUpRight } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import type { ClaudeCodeConnection } from './claudeCode.svelte';
  import Notice from './Notice.svelte';
  import { claudeCodeProvider, providerName } from './providers';
  import { signInNotice } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, claude, owner, active, onPick, disabled = false }: {
    wb: WorkbenchState;
    claude: ClaudeCodeConnection;
    /** Whose sign-ins these are: the cards of one page share it. */
    owner: symbol;
    active: boolean;
    /** The picker shows Claude Code's models. */
    onPick?: () => void;
    disabled?: boolean;
  } = $props();
  const name = providerName(claudeCodeProvider);
  let ownsLogin = $derived(claude.ownsLogin(owner));
  let waiting = $derived(!!claude.action || claude.account === 'signing_in');
  let status = $derived.by(() => {
    if (claude.action === 'find') return wb.text.claudeFinding;
    if (claude.action === 'login' || claude.account === 'signing_in') return wb.text.signInWait;
    switch (claude.account) {
      case 'connected': return claude.billed ? wb.text.claudePerUse : wb.text.claudePlan;
      case 'signed_out': return wb.text.signedOut;
      case 'not_installed': return wb.text.claudeNotInstalled;
      case 'too_old': return wb.text.claudeTooOld.replace('{version}', claude.found?.minimum ?? '');
      case 'unavailable': return wb.text.nativeKeyOnly;
      // What went wrong stands below.
      default: return claude.accountError ? null : wb.text.claudeFinding;
    }
  });
  let missing = $derived(claude.account === 'not_installed' || claude.account === 'too_old');
  let problem = $derived(claude.problem && signInNotice(wb.text, claude.problem.title, claude.problem));
  let moveFocusToCancel = false;
  let opening = $state(false);
  let pageError = $state(false);

  onDestroy(() => claude.cancelLogin(owner));
  $effect(() => {
    if (active) return () => claude.cancelLogin(owner);
  });

  function login(event: MouseEvent) {
    moveFocusToCancel = document.activeElement === event.currentTarget;
    onPick?.();
    void claude.login(owner);
  }

  function focusCancel(button: HTMLButtonElement) {
    if (moveFocusToCancel && document.activeElement === document.body) button.focus();
    moveFocusToCancel = false;
  }

  async function openGuide() {
    if (opening) return;
    opening = true;
    pageError = false;
    try { await wb.client.call('open_provider_page', { page: 'claude_code_install' }); }
    catch { pageError = true; }
    finally { opening = false; }
  }
</script>

<section class={['record-card stack', { active }]} aria-label={name} aria-current={active || undefined}>
  <div class="actions justify-between">
    <strong>{name}{#if claude.found?.version}<small class="mono subtle ms-2">{claude.found.version}</small>{/if}</strong>
    {#if status}
      <span class={[claude.account === 'unavailable' ? 'factline' : 'badge', { good: claude.account === 'connected' && !waiting && !claude.billed }]} role="status">
        <span>{status}{#if claude.label}{' · '}<bdi>{claude.label}</bdi>{/if}</span>
      </span>
    {/if}
  </div>
  <div class="actions">
    {#if ownsLogin}
      <button class="control" type="button" {@attach focusCancel} onclick={() => claude.cancelLogin(owner)}>{wb.text.cancel}</button>
    {:else if !waiting}
      {#if missing}
        <button class="control" type="button" disabled={disabled || opening} onclick={openGuide}>
          {claude.account === 'too_old' ? wb.text.claudeUpdate : wb.text.claudeInstall}<ArrowUpRight size={14} strokeWidth={1.5} />
        </button>
      {:else if claude.account === 'signed_out'}
        <button class="control" type="button" {disabled} onclick={login}>{wb.text.claudeSignIn}</button>
      {:else if claude.account === 'connected'}
        {#if onPick && !active}<button class="control" type="button" {disabled} onclick={onPick}>{wb.text.models}</button>{/if}
        <button class="control quiet" type="button" {disabled} onclick={login}>{wb.text.claudeSwitch}</button>
      {/if}
      {#if missing || claude.accountError || claude.actionError}
        <button class="control quiet" type="button" {disabled} onclick={() => claude.find()}>{wb.text.claudeFind}</button>
        <button class="control quiet" type="button" {disabled} onclick={() => claude.find(true)}>{wb.text.claudeFile}</button>
      {/if}
    {/if}
  </div>
  {#if claude.found?.ignored.length}
    <p class="factline"><span>{wb.text.claudeIgnored}</span><span class="mono">{claude.found.ignored.join(' · ')}</span></p>
  {/if}
  {#if problem}<Notice text={wb.text} notice={problem} />{/if}
  {#if pageError}<Notice text={wb.text} notice={{ title: 'providerPageError' }} />{/if}
</section>

<style>
  .active { border-color: var(--cream); }
</style>
