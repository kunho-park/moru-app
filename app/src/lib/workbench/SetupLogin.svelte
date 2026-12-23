<script lang="ts">
  import { ArrowUpRight, Check } from '@lucide/svelte';
  import { onDestroy, tick } from 'svelte';
  import { accountCopy } from './accountCopy';
  import ClaudeCodeAccount from './ClaudeCodeAccount.svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import Participation from './Participation.svelte';
  import type { PlanConnections } from './plans.svelte';
  import { chatgptProvider, claudeApiProvider, codexProvider, providerName } from './providers';
  import { setupRequest, type SetupCatalog } from './setupCatalog.svelte';
  import { setupCopy } from './setupCopy';
  import { signInNotice } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, plans, catalog, provider, choose }: {
    wb: WorkbenchState; plans: PlanConnections; catalog: SetupCatalog; provider: string; choose: (id: string) => void;
  } = $props();
  const owner = Symbol();
  const scope = new AbortController();
  const id = $props.id();
  let copy = $derived(setupCopy[wb.locale]);
  let account = $derived(accountCopy(wb.locale));
  let probe = $derived(catalog.states.get(provider));
  let name = $derived(providerName(provider));
  let claude = $derived(plans.of(provider) === plans.claude ? plans.claude : null);
  let plan = $derived(claude ? null : plans.of(provider));
  let chatgpt = $derived(provider === chatgptProvider ? plans.chatgpt : null);
  let code = $derived(provider === codexProvider ? plans.codex.code : null);
  let profiles = $derived(chatgpt?.profiles.state === 'ready' ? chatgpt.profiles.items : []);
  let waiting = $derived(!!plan?.action || plan?.account === 'signing_in');
  let problem = $derived(plan?.problem && signInNotice(wb.text, plan.problem.title, plan.problem));
  let key = $state('');
  let storage = $state<'idle' | 'saving' | 'uncertain' | 'error' | 'token' | 'saved'>('idle');
  // A key saved earlier in this setup shows as saved when the step opens again.
  let shown = $derived(storage === 'idle' && catalog.keys.has(provider) ? 'saved' : storage);
  let pending = $state(false);
  let pageFailed = $state(false);
  let opening = $state(false);
  onDestroy(() => { scope.abort(); plans.chatgpt.cancelLogin(owner); plans.codex.cancelLogin(owner); });

  async function saveKey() {
    if (!key.trim() || pending || wb.client.kind !== 'native') return;
    pending = true;
    storage = 'saving';
    const request = catalog.saveKey(provider, key.trim());
    key = '';
    try {
      const result = await request;
      if (!scope.signal.aborted) storage = result;
    } finally { pending = false; }
  }
  async function open(page: 'anthropic_console' | 'chatgpt_usage' | 'codex_device') {
    if (opening || wb.client.kind !== 'native') return;
    pageFailed = false;
    opening = true;
    try { await setupRequest(wb.client.call('open_provider_page', { page }), scope.signal, 8000); }
    catch { if (!scope.signal.aborted) pageFailed = true; }
    finally { opening = false; }
  }
  /** Codex's sign-in in place of the one that is waiting or did not go through. */
  function codexInstead(event: MouseEvent) {
    plans.chatgpt.cancelLogin(owner);
    choose(codexProvider);
    void login(event, () => plans.codex.login(owner));
  }
  async function login(event: MouseEvent, start: () => Promise<void>) {
    const keyboardFocus = document.activeElement === event.currentTarget;
    const result = start();
    await tick();
    if (keyboardFocus && document.activeElement === document.body) document.getElementById(`${id}-cancel`)?.focus();
    await result;
    await tick();
    if (keyboardFocus && document.activeElement === document.body) document.getElementById(`${id}-plan`)?.focus();
  }
  function escape(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
    const waited = claude ?? plan;
    if (waited?.ownsLogin(owner)) { event.preventDefault(); waited.cancelLogin(owner); }
    else if (wb.signingIn) { event.preventDefault(); wb.cancelSignIn(); }
  }
</script>

<svelte:window onkeydown={escape} />

<div class="login-content">
  <section class="instructions" aria-label={name}>
    {#if claude}
      <ClaudeCodeAccount {wb} {claude} {owner} active />
    {:else if plan}
      <div class="line"><div class="instruction">
        <h2 id={`${id}-plan`} tabindex="-1">{plan.account === 'connected' && !waiting ? copy.signedIn : wb.text.chatGptPlan}</h2>
        {#if plan.ownsLogin(owner)}<p role="status">{code ? wb.text.codexEnterCode : account.chatGptBrowser}</p>
          {#if code}<p>{wb.text.codexCode} · <strong class="mono">{code.code}</strong></p>{/if}
          <div class="actions">
            {#if code}<button type="button" class="control primary" disabled={opening} onclick={() => open('codex_device')}>{wb.text.codexOpenPage}<ArrowUpRight size={14} aria-hidden="true" /></button>{/if}
            <button type="button" id={`${id}-cancel`} class="control" onclick={() => plan.cancelLogin(owner)}>{wb.text.chatGptCancel}</button>
          </div>
        {:else if waiting}<p role="status">{plan.action === 'cancel' ? account.chatGptCancelling : account.chatGptPending}</p>
        {:else if plan.account === 'signed_out' || plan.account === 'needs_consent' || plan.account === 'expired'}
          {#if plan.account === 'needs_consent'}<p>{wb.text.chatGptNeedsConsent}</p>{:else if plan.account === 'expired'}<p>{wb.text.codexExpired}{#if plan.label} · <bdi>{plan.label}</bdi>{/if}</p>{/if}
          <div class="actions">
            {#if chatgpt}<button type="button" class="control primary" data-oai-siwc-button="" onclick={(event) => login(event, () => plans.chatgpt.login(owner))}>{wb.text.chatGptSignIn}</button>
            {:else}<button type="button" class="control primary" onclick={(event) => login(event, () => plans.codex.login(owner))}>{wb.text.codexSignIn}</button>
              <button type="button" class="control quiet" onclick={(event) => login(event, () => plans.codex.login(owner, { device: true }))}>{wb.text.codexDevice}</button>{/if}
          </div>
        {:else if plan.account === 'connected'}
          <p class="ok-text"><Check size={14} aria-hidden="true" />{wb.text.chatGptConnected}{#if plan.label} · <bdi>{plan.label}</bdi>{/if}</p>
          <div class="actions">
            {#if chatgpt}<button type="button" class="control" data-oai-siwc-button="" onclick={(event) => login(event, () => plans.chatgpt.login(owner, { newAccount: true }))}>{wb.text.chatGptAdd}</button>
            {:else}<button type="button" class="control" onclick={(event) => login(event, () => plans.codex.login(owner))}>{wb.text.codexSwitch}</button>{/if}
            <button type="button" class="control quiet" disabled={opening} onclick={() => open('chatgpt_usage')}>{wb.text.chatGptManage}<ArrowUpRight size={14} aria-hidden="true" /></button>
            <button type="button" class="control quiet" onclick={() => plan.logout()}>{wb.text.chatGptSignOut}</button></div>
        {:else}<p role="status">{plan.account === 'unavailable' ? wb.text.chatGptUnavailable : plan.accountError ? wb.text.chatGptAccountError : wb.text.chatGptChecking}</p>{/if}
        {#if !waiting && profiles.some(p => !p.active)}<details><summary>{wb.text.chatGptProfiles}</summary><div class="actions">
          {#each profiles.filter(p => !p.active) as profile (profile.id)}<button class="control" type="button" data-oai-siwc-button="" onclick={(event) => login(event, () => plans.chatgpt.login(owner, { profile: profile.id }))}><bdi>{profile.label}</bdi></button>{/each}
        </div></details>{/if}
        {#if problem}<p class="danger-text" role="alert">{problem.cause ?? wb.text[problem.title]}</p>{/if}
        {#if chatgpt?.offerCodex}<div><button type="button" class="control quiet" onclick={codexInstead}>{wb.text.codexInstead}</button></div>{/if}
        {#if plan.accountError || plan.catalog.state === 'error' || chatgpt?.profiles.state === 'error'}<div><button class="control" type="button" onclick={() => plan.refresh()}>{copy.findAgain}</button></div>{/if}
      </div></div>
    {:else}
      <div class="line"><div class="instruction"><h2>{name} · {wb.text.apiKey}</h2>
        {#if wb.client.kind === 'native'}<form onsubmit={(e) => { e.preventDefault(); void saveKey(); }}>
          <input class="field" aria-label={wb.text.apiKey} type="password" autocomplete="off" spellcheck="false" bind:value={key} disabled={pending} />
          <button type="submit" class="control" disabled={pending || !key.trim()}>{shown === 'saving' ? wb.text.saving : wb.text.saveKey}</button></form>
          <p role="status" class={{ 'ok-text': shown === 'saved' }}>{shown === 'idle' ? copy.keyUnverified : shown === 'saved' ? wb.text.keySaved : shown === 'error' ? wb.text.keyError : shown === 'token' ? wb.text.claudeTokenKey : shown === 'uncertain' ? copy.saveUnconfirmed : copy.savePending}</p>
        {:else}<p>{wb.text.nativeKeyOnly}</p>{/if}
        {#if provider === claudeApiProvider}<div><button class="control quiet" type="button" disabled={opening || wb.client.kind !== 'native'} onclick={() => open('anthropic_console')}>{wb.text.claudeConsole}<ArrowUpRight size={13} aria-hidden="true" /></button></div>{/if}
      </div></div>
      <div class="line"><div class="instruction"><h2>{copy.apiCatalog}</h2><p role="status">{probe?.state === 'ready' ? copy.found.replace('{n}', wb.number(probe.models.length)) : copy[probe?.state ?? 'checking']}</p></div></div>
    {/if}
    {#if pageFailed}<p class="danger-text problem" role="alert">{wb.text.providerPageError}</p>{/if}
  </section>
  <section class="community" aria-labelledby={id}>
    <header><h2 id={id}>{copy.community}</h2><small>{copy.optional}</small></header>
    <DiscordAccount {wb} />
    <Participation {wb} />
  </section>
</div>

<style>
  .login-content { max-width:762px; }
  .instructions { border:1px solid var(--line); background:var(--surface); border-radius:var(--radius-card); }
  .line { padding:16px 24px; }
  .line + .line { border-top:1px solid var(--line-soft); }
  .instruction, .community { display:grid; gap:8px; }
  h2 { font-size:var(--text-base); font-weight:650; } p, small, details { font-size:var(--text-sm); color:var(--fg-muted); }
  .ok-text { display:flex; align-items:center; gap:6px; color:var(--ok); } .danger-text { color:var(--danger); } .problem { padding:10px 24px; }
  form, header { display:flex; align-items:center; gap:8px; } form input { max-width:370px; min-width:0; } summary { cursor:pointer; min-height:44px; display:flex; align-items:center; } details .actions { margin-top:8px; }
  .community { margin-top:24px; gap:12px; } .community small { font-size:var(--text-xs); }
  @media (max-width:850px) { .line { padding:12px; } }
</style>
