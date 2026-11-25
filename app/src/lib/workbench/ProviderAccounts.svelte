<script lang="ts" module>
  import { SvelteSet } from 'svelte/reactivity';
  const seenWelcome = new SvelteSet<string>();

  function greeted(key: string): boolean {
    if (seenWelcome.has(key)) return true;
    try { return localStorage.getItem(key) === '1'; } catch { return false; }
  }
</script>

<script lang="ts">
  import { ArrowUpRight, KeyRound } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { accountCopy } from './accountCopy';
  import type { ChatGptConnection } from './chatgpt.svelte';
  import type { Key } from './copy';
  import type { ChatGptAccount } from './ipc';
  import Notice from './Notice.svelte';
  import type { WorkbenchState } from './state.svelte';
  import Window from './Window.svelte';

  type Page = 'chatgpt_usage' | 'claude' | 'anthropic_console' | 'anthropic_terms';
  let { wb, chatgpt, active, onChatGpt, onClaudeApi, disabled = false }: {
    wb: WorkbenchState;
    chatgpt: ChatGptConnection;
    active: boolean;
    onChatGpt: () => void;
    onClaudeApi?: () => void;
    disabled?: boolean;
  } = $props();
  const statusLabels = {
    signed_out: 'signedOut', signing_in: 'signInWait', connected: 'chatGptConnected',
    needs_consent: 'chatGptNeedsConsent', unavailable: 'chatGptUnavailable',
  } satisfies Record<ChatGptAccount, Key>;
  const owner = Symbol();
  const guidance = $props.id();
  let moveFocusToCancel = false;
  let copy = $derived(accountCopy(wb.locale));
  let ownsLogin = $derived(chatgpt.ownsLogin(owner));
  let waiting = $derived(!!chatgpt.action || chatgpt.account === 'signing_in');
  let status = $derived(ownsLogin ? wb.text.signInWait
    : chatgpt.action === 'chatgpt_cancel' ? copy.chatGptCancelling
    : chatgpt.action === 'chatgpt_logout' ? copy.signingOut
    : waiting ? copy.chatGptPending
    : chatgpt.account ? wb.text[statusLabels[chatgpt.account]]
    : wb.text[chatgpt.accountError ? 'chatGptAccountError' : 'chatGptChecking']);
  let canOpenPage = $derived(wb.client.kind === 'native' && !disabled);
  let profiles = $derived(chatgpt.profiles.state === 'ready' ? chatgpt.profiles.items : []);
  let otherProfiles = $derived(profiles.filter((profile) => !profile.active));
  let opening = $state(false);
  let pageError = $state(false);
  let welcomeKey = $derived(chatgpt.account === 'connected' && !chatgpt.action && chatgpt.activeProfile
    ? `moru:chatgpt-plan-welcome:${chatgpt.activeProfile.id}` : null);
  let welcome = $derived(active && welcomeKey !== null && !greeted(welcomeKey));

  onDestroy(() => chatgpt.cancelLogin(owner));
  $effect(() => {
    const connection = chatgpt;
    if (active) return () => connection.cancelLogin(owner);
  });

  function acknowledge() {
    if (!welcomeKey) return;
    seenWelcome.add(welcomeKey);
    try { localStorage.setItem(welcomeKey, '1'); } catch { /* The app still remembers for this session. */ }
  }

  function login(event: MouseEvent, args: { profile?: string; newAccount?: boolean } = {}) {
    moveFocusToCancel = document.activeElement === event.currentTarget;
    onChatGpt();
    void chatgpt.login(owner, args);
  }

  function focusCancel(button: HTMLButtonElement) {
    if (moveFocusToCancel && document.activeElement === document.body) button.focus();
    moveFocusToCancel = false;
  }

  async function openPage(page: Page) {
    if (!canOpenPage || opening) return;
    opening = true;
    pageError = false;
    try { await wb.client.call('open_provider_page', { page }); }
    catch { pageError = true; }
    finally { opening = false; }
  }
</script>

<section class={['record-card stack', { active }]} aria-label="ChatGPT" aria-current={active || undefined}>
  <div class="actions justify-between">
    <strong>ChatGPT</strong>
    <span class={[chatgpt.account === 'unavailable' ? 'factline' : 'badge', { good: chatgpt.account === 'connected' && !chatgpt.action }]} role="status">
      {status}{#if chatgpt.activeProfile} · <bdi>{chatgpt.activeProfile.label}</bdi>{/if}
    </span>
  </div>
  {#if chatgpt.account !== 'unavailable'}<p class="factline">{wb.text.chatGptPlanInfo}</p>{/if}
  {#if ownsLogin}<p class="factline" id={guidance}>{copy.chatGptBrowser}</p>{/if}
  <div class="actions">
    {#if ownsLogin}
      <button class="control" type="button" {@attach focusCancel} aria-describedby={guidance}
        onclick={() => chatgpt.cancelLogin(owner)}>{wb.text.chatGptCancel}</button>
    {:else if !waiting && (chatgpt.account === 'signed_out' || chatgpt.account === 'needs_consent')}
      <button class="control" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event)}>
        {wb.text.chatGptSignIn}
      </button>
    {:else if !waiting && chatgpt.account === 'connected' && !active}
      <button class="control" type="button" disabled={disabled} onclick={onChatGpt}>{wb.text.chatGptModels}</button>
    {/if}
    {#if !waiting && (chatgpt.account === 'connected' || chatgpt.account === 'needs_consent')}
      <button class="control quiet" type="button" disabled={!canOpenPage || opening} onclick={() => openPage('chatgpt_usage')}>
        {wb.text.chatGptManage}<ArrowUpRight size={14} strokeWidth={1.5} />
      </button>
      <button class="control quiet" type="button" disabled={disabled} onclick={() => chatgpt.logout()}>
        {wb.text.chatGptSignOut}
      </button>
    {/if}
    {#if !waiting && profiles.length}
      <button class="control quiet" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event, { newAccount: true })}>
        {wb.text.chatGptAdd}
      </button>
    {/if}
  </div>
  {#if !waiting && otherProfiles.length}
    <details class="detail-text">
      <summary>{wb.text.chatGptProfiles}</summary>
      <div class="actions mt-2">
        {#each otherProfiles as profile (profile.id)}
          <button class="control" type="button" data-oai-siwc-button="" disabled={disabled} onclick={(event) => login(event, { profile: profile.id })}>
            <bdi>{profile.label}</bdi>
          </button>
        {/each}
      </div>
    </details>
  {/if}
  {#if chatgpt.actionError}<Notice text={wb.text} notice={{ title: chatgpt.actionError === 'chatgpt_login' ? 'chatGptSignInError' : 'chatGptActionError' }} />{/if}
  {#if chatgpt.profiles.state === 'error'}<Notice text={wb.text} notice={{ title: 'chatGptProfilesError' }} />{/if}
  {#if !chatgpt.action && (chatgpt.account === 'signing_in' || chatgpt.accountError || chatgpt.profiles.state === 'error')}
    <div><button class="control" type="button" disabled={disabled} onclick={() => chatgpt.refresh()}>{wb.text.refresh}</button></div>
  {/if}
</section>

{#if onClaudeApi}
  <section class="record-card stack" aria-label="Claude">
    <strong>Claude</strong>
    <div class="provider-path">
      <div class="actions">
        <button class="control" type="button" disabled={!canOpenPage || opening} onclick={() => openPage('claude')}>
          {wb.text.claudeOfficialSignIn}<ArrowUpRight size={14} strokeWidth={1.5} />
        </button>
      </div>
      <p class="factline">{wb.text.claudeOfficialOnly}</p>
    </div>
    <div class="provider-path">
      <div class="actions">
        <button class="control" type="button" disabled={!canOpenPage} onclick={onClaudeApi}>
          <KeyRound size={15} strokeWidth={1.5} />{wb.text.claudeApiConnect}
        </button>
        <button class="control quiet" type="button" disabled={!canOpenPage || opening} onclick={() => openPage('anthropic_console')}>
          {wb.text.claudeConsole}<ArrowUpRight size={14} strokeWidth={1.5} />
        </button>
      </div>
      <p class="factline">{wb.text.claudeApiBilling}</p>
    </div>
    <div class="terms">
      <p class="factline">{wb.text.claudeTermsNotice}</p>
      <button class="control quiet" type="button" disabled={!canOpenPage || opening} onclick={() => openPage('anthropic_terms')}>
        {wb.text.claudeTerms}<ArrowUpRight size={14} strokeWidth={1.5} />
      </button>
    </div>
    {#if wb.client.kind !== 'native'}<p class="factline">{wb.text.providerPageNativeOnly}</p>{/if}
  </section>
{/if}
{#if pageError}<Notice text={wb.text} notice={{ title: 'providerPageError' }} />{/if}

{#if welcome}
  <Window title={wb.text.chatGptWelcome} closeLabel={wb.text.close} close={acknowledge} width={440}>
    <div class="stack">
      <p>{wb.text.chatGptWelcomeInfo}</p>
      <div class="actions justify-end"><button class="control primary" type="button" onclick={acknowledge}>{wb.text.gotIt}</button></div>
    </div>
  </Window>
{/if}

<style>
  .active { border-color: var(--cream); }
  .provider-path { display: grid; gap: 4px; }
  .terms { border-top: 1px solid var(--line); padding-top: 8px; }
  .terms button { margin-inline-start: -10px; }
</style>
