<script lang="ts">
  import { ArrowUpRight, Check, LogIn, LogOut, UserRound, X } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { accountCopy } from './accountCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, onConnected }: { wb: WorkbenchState; onConnected?: () => void } = $props();
  type Problem = 'discordSignInError' | 'discordSignOutError' | 'discordCommunityError';
  let problem = $state<Problem | null>(null);
  let attempt = $state<symbol | null>(null);
  let joining = $state(false);
  let copy = $derived(accountCopy(wb.locale));
  let canJoin = $derived(wb.client.kind === 'native' && !!wb.webOrigin);
  const guidance = $props.id();

  function cancel() {
    if (!attempt) return;
    attempt = null;
    wb.cancelSignIn();
  }

  onDestroy(cancel);

  async function signIn() {
    if (!wb.webOrigin || wb.account || wb.signingIn || wb.signingOut || attempt) return;
    const started = Symbol();
    attempt = started;
    problem = null;
    let connected = false;
    try { connected = await wb.signIn(); }
    catch { if (attempt === started) problem = 'discordSignInError'; }
    if (attempt !== started) return;
    attempt = null;
    if (connected) onConnected?.();
  }

  async function signOut() {
    if (!wb.account || wb.signingIn || wb.signingOut) return;
    problem = null;
    try { await wb.signOut(); }
    catch { problem = 'discordSignOutError'; }
  }

  async function joinCommunity() {
    if (!canJoin || joining || wb.signingIn || wb.signingOut) return;
    joining = true;
    problem = null;
    try { await wb.client.call('join_community', {}); }
    catch { problem = 'discordCommunityError'; }
    finally { joining = false; }
  }
</script>

<section class="record-card stack" aria-label={wb.text.discord}>
  <div class="account-summary">
    <span class="account-mark" aria-hidden="true"><UserRound size={20} strokeWidth={1.5} /></span>
    <div class="min-w-0 flex-1">
      <strong>{wb.text.discord}</strong>
      <p class="factline">{copy.communityUse}</p>
    </div>
    <span class={['badge', { good: wb.account && !wb.signingOut }]} role="status">
      {#if wb.signingIn}{wb.text.signInWait}
      {:else if wb.signingOut}{copy.signingOut}
      {:else if wb.account}<Check size={12} strokeWidth={2} />{copy.connected}
      {:else if wb.webOrigin}{wb.text.signedOut}
      {:else}{wb.text.webUnavailable}{/if}
    </span>
  </div>

  {#if wb.account}<p class="account-name"><bdi>{wb.account.name}</bdi></p>{/if}
  {#if wb.signingIn}<p class="factline" id={guidance}>{copy.discordBrowser}</p>{/if}
  {#if problem}<p class="danger-text" role="alert">{copy[problem]}</p>{/if}

  <div class="actions">
    {#if wb.account}
      <button type="button" class="control" disabled={wb.signingOut || wb.signingIn} onclick={signOut}>
        <LogOut size={15} strokeWidth={1.5} />{wb.text.signOut}
      </button>
    {:else if wb.webOrigin}
      <button type="button" class={['control', { primary: !wb.signingIn }]}
        disabled={wb.signingOut || (wb.signingIn && !attempt)}
        aria-describedby={wb.signingIn ? guidance : undefined}
        onclick={() => wb.signingIn ? cancel() : signIn()}>
        {#if wb.signingIn}<X size={15} strokeWidth={1.5} />{copy.discordCancel}
        {:else}<LogIn size={15} strokeWidth={1.5} />{wb.text.signIn}{/if}
      </button>
    {/if}
    {#if canJoin}
      <button type="button" class="control quiet" disabled={joining || wb.signingIn || wb.signingOut} onclick={joinCommunity}>
        {wb.text.joinDiscord}<ArrowUpRight size={14} strokeWidth={1.5} />
      </button>
    {/if}
  </div>
</section>

<style>
  .account-summary { display: flex; flex-wrap: wrap; align-items: center; gap: 12px; }
  .account-mark { flex: none; display: grid; place-items: center; width: 40px; height: 40px; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--bg-deep); color: var(--cream); }
  .account-name { color: var(--fg-2); overflow-wrap: anywhere; }
</style>
