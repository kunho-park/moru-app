<script lang="ts">
  import { ArrowUpRight, Check, RefreshCw } from '@lucide/svelte';
  import { onDestroy, tick } from 'svelte';
  import { accountCopy } from './accountCopy';
  import type { ChatGptConnection } from './chatgpt.svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import Participation from './Participation.svelte';
  import { chatgptProvider, claudeApiProvider, isLocalProvider } from './providers';
  import { providerNames, setupRequest, type SetupCatalog } from './setupCatalog.svelte';
  import { setupCopy } from './setupCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, chatgpt, catalog, provider }: { wb: WorkbenchState; chatgpt: ChatGptConnection; catalog: SetupCatalog; provider: string } = $props();
  const owner = Symbol();
  const scope = new AbortController();
  const id = $props.id();
  let copy = $derived(setupCopy[wb.locale]);
  let account = $derived(accountCopy(wb.locale));
  let probe = $derived(catalog.states.get(provider));
  let name = $derived(providerNames.get(provider) ?? provider);
  let profiles = $derived(chatgpt.profiles.state === 'ready' ? chatgpt.profiles.items : []);
  let waiting = $derived(!!chatgpt.action || chatgpt.account === 'signing_in');
  let key = $state('');
  let storage = $state<'idle' | 'saving' | 'uncertain' | 'error' | 'saved'>('idle');
  let pending = $state(false);
  let pageFailed = $state(false);
  let opening = $state(false);
  onDestroy(() => { scope.abort(); chatgpt.cancelLogin(owner); });

  async function saveKey() {
    if (!key.trim() || pending || wb.client.kind !== 'native') return;
    pending = true;
    storage = 'saving';
    const request = wb.client.call('set_provider_key', { provider, key: key.trim() });
    key = '';
    try {
      const saved = await setupRequest(request.then(() => true, () => false), scope.signal, 20_000);
      if (!scope.signal.aborted) storage = saved ? 'saved' : 'error';
    } catch { if (!scope.signal.aborted) storage = 'uncertain'; }
    finally { pending = false; }
  }
  async function open(page: 'anthropic_console' | 'anthropic_terms' | 'chatgpt_usage') {
    if (opening || wb.client.kind !== 'native') return;
    pageFailed = false;
    opening = true;
    try { await setupRequest(wb.client.call('open_provider_page', { page }), scope.signal, 8000); }
    catch { if (!scope.signal.aborted) pageFailed = true; }
    finally { opening = false; }
  }
  async function login(event: MouseEvent, args: { profile?: string; newAccount?: boolean } = {}) {
    const keyboardFocus = document.activeElement === event.currentTarget;
    const result = chatgpt.login(owner, args);
    await tick();
    if (keyboardFocus && document.activeElement === document.body) document.getElementById(`${id}-cancel`)?.focus();
    await result;
    await tick();
    if (keyboardFocus && document.activeElement === document.body) document.getElementById(`${id}-plan`)?.focus();
  }
  function escape(event: KeyboardEvent) {
    if (event.key !== 'Escape' || event.defaultPrevented || event.isComposing) return;
    if (chatgpt.ownsLogin(owner)) { event.preventDefault(); chatgpt.cancelLogin(owner); }
    else if (wb.signingIn) { event.preventDefault(); wb.cancelSignIn(); }
  }
</script>

<svelte:window onkeydown={escape} />

<div class="login-content">
  <section class="instructions" aria-label={name}>
    {#if provider === chatgptProvider}
      <div class="line"><span class="n">1</span><div class="instruction"><h2>{wb.text.chatGptPlan}</h2><p>{wb.text.chatGptPlanInfo}</p></div></div>
      <div class="line"><span class="n">2</span><div class="instruction">
        <h2 id={`${id}-plan`} tabindex="-1">{chatgpt.account === 'connected' && !waiting ? copy.signedIn : copy.login}</h2>
        {#if chatgpt.ownsLogin(owner)}<p role="status">{account.chatGptBrowser}</p>
          <div><button type="button" id={`${id}-cancel`} class="control" onclick={() => chatgpt.cancelLogin(owner)}>{wb.text.chatGptCancel}</button></div>
        {:else if waiting}<p role="status">{chatgpt.action === 'chatgpt_cancel' ? account.chatGptCancelling : account.chatGptPending}</p>
        {:else if chatgpt.account === 'signed_out' || chatgpt.account === 'needs_consent'}
          {#if chatgpt.account === 'needs_consent'}<p>{wb.text.chatGptNeedsConsent}</p>{/if}
          <div><button type="button" class="control primary" data-oai-siwc-button="" onclick={(event) => login(event)}>{wb.text.chatGptSignIn}</button></div>
        {:else if chatgpt.account === 'connected'}
          <p class="ok-text"><Check size={14} aria-hidden="true" />{wb.text.chatGptConnected}{#if chatgpt.activeProfile} · <bdi>{chatgpt.activeProfile.label}</bdi>{/if}</p>
          <div class="actions"><button type="button" class="control" data-oai-siwc-button="" onclick={(event) => login(event, { newAccount: true })}>{wb.text.chatGptAdd}</button>
            <button type="button" class="control quiet" disabled={opening} onclick={() => open('chatgpt_usage')}>{wb.text.chatGptManage}<ArrowUpRight size={14} aria-hidden="true" /></button>
            <button type="button" class="control quiet" onclick={() => chatgpt.logout()}>{wb.text.chatGptSignOut}</button></div>
        {:else}<p role="status">{chatgpt.account === 'unavailable' ? wb.text.chatGptUnavailable : chatgpt.accountError ? wb.text.chatGptAccountError : wb.text.chatGptChecking}</p>{/if}
        {#if !waiting && profiles.some(p => !p.active)}<details><summary>{wb.text.chatGptProfiles}</summary><div class="actions">
          {#each profiles.filter(p => !p.active) as profile (profile.id)}<button class="control" type="button" data-oai-siwc-button="" onclick={(event) => login(event, { profile: profile.id })}><bdi>{profile.label}</bdi></button>{/each}
        </div></details>{/if}
        {#if chatgpt.actionError}<p class="danger-text" role="alert">{chatgpt.actionError === 'chatgpt_login' ? wb.text.chatGptSignInError : wb.text.chatGptActionError}</p>{/if}
        {#if chatgpt.accountError || chatgpt.profiles.state === 'error'}<div><button class="control" type="button" onclick={() => chatgpt.refresh()}>{copy.findAgain}</button></div>{/if}
      </div></div>
    {:else if isLocalProvider(provider)}
      <div class="line"><span class="n">1</span><div class="instruction"><h2>{name}</h2><p role="status">{probe?.state === 'ready' ? `${wb.client.kind === 'native' ? copy.available : copy.responded} · ${copy.found.replace('{n}', wb.number(probe.models.length))}` : copy[probe?.state ?? 'checking']}</p>
        {#if probe?.state === 'ready' && probe.models.length}<ul class="models">{#each probe.models as model (model.id)}<li>{model.name}</li>{/each}</ul>{/if}
        <div><button type="button" class="control" disabled={probe?.state === 'checking'} onclick={() => catalog.load(provider, true)}><RefreshCw size={14} aria-hidden="true" />{copy.findAgain}</button></div>
      </div></div>
    {:else}
      <div class="line"><span class="n">1</span><div class="instruction"><h2>{name} · {wb.text.apiKey}</h2>
        {#if wb.client.kind === 'native'}<form onsubmit={(e) => { e.preventDefault(); void saveKey(); }}>
          <input class="field" aria-label={wb.text.apiKey} type="password" autocomplete="off" spellcheck="false" bind:value={key} disabled={pending} />
          <button type="submit" class="control" disabled={pending || !key.trim()}>{storage === 'saving' ? wb.text.saving : wb.text.saveKey}</button></form>
          <p role="status" class={{ 'ok-text': storage === 'saved' }}>{storage === 'idle' ? copy.keyUnverified : storage === 'saved' ? wb.text.keySaved : storage === 'error' ? wb.text.keyError : storage === 'uncertain' ? copy.saveUnconfirmed : copy.savePending}</p>
        {:else}<p>{wb.text.nativeKeyOnly}</p>{/if}
        {#if provider === claudeApiProvider}<p>{wb.text.claudeApiBilling}</p><details><summary>{wb.text.claudeTerms}</summary><p>{wb.text.claudeTermsNotice}</p><div class="actions">
          <button class="control" type="button" disabled={opening || wb.client.kind !== 'native'} onclick={() => open('anthropic_console')}>{wb.text.claudeConsole}</button>
          <button class="control quiet" type="button" disabled={opening || wb.client.kind !== 'native'} onclick={() => open('anthropic_terms')}>{wb.text.claudeTerms}<ArrowUpRight size={13} aria-hidden="true" /></button></div></details>{/if}
      </div></div>
      <div class="line"><span class="n">2</span><div class="instruction"><h2>{copy.apiCatalog}</h2><p role="status">{probe?.state === 'ready' ? copy.found.replace('{n}', wb.number(probe.models.length)) : copy[probe?.state ?? 'checking']}</p></div></div>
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
  .line { display:grid; grid-template-columns:24px minmax(0,1fr); gap:20px; padding:16px 24px; }
  .line + .line { border-top:1px solid var(--line-soft); }
  .n { display:grid; place-items:center; background:var(--surface-2); border-radius:50%; width:24px; height:24px; color:var(--fg-2); font-size:var(--text-xs); }
  .instruction, .community { display:grid; gap:8px; }
  h2 { font-size:var(--text-base); font-weight:650; } p, small, details { font-size:var(--text-sm); color:var(--fg-muted); }
  .ok-text { display:flex; align-items:center; gap:6px; color:var(--ok); } .danger-text { color:var(--danger); } .problem { padding:10px 24px; }
  .models { display:flex; gap:6px 12px; flex-wrap:wrap; max-height:84px; overflow:auto; color:var(--fg-2); font:var(--text-xs)/1.5 var(--font-mono); }
  form, header { display:flex; align-items:center; gap:8px; } form input { max-width:370px; min-width:0; } summary { cursor:pointer; } details .actions { margin-top:8px; }
  .community { margin-top:24px; gap:12px; } .community small { font-size:var(--text-xs); }
  @media (max-width:850px) { .line { padding:12px; gap:10px; } }
</style>
