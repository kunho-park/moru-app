<script lang="ts">
  import { ArrowUpRight, Search } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import type { ChatGptConnection } from './chatgpt.svelte';
  import { chatgptProvider, isLocalProvider, localProviders, publicProviders } from './providers';
  import { defaultPorts, providerNames, setupRequest, type SetupCatalog } from './setupCatalog.svelte';
  import { setupCopy } from './setupCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, chatgpt, catalog, provider, choose, login }: {
    wb: WorkbenchState; chatgpt: ChatGptConnection; catalog: SetupCatalog; provider: string;
    choose: (id: string) => void; login: () => void;
  } = $props();
  const group = $props.id();
  const scope = new AbortController();
  onDestroy(() => scope.abort());
  let query = $state('');
  let expanded = $state(false);
  let opening = $state(false);
  let pageError = $state(false);
  let copy = $derived(setupCopy[wb.locale]);
  const featured = ['openrouter', 'deepseek', 'dashscope', 'moonshot', 'zai', 'minimax', 'openai', 'anthropic', 'google', 'xai', 'mistral', 'groq'];
  const providers = [...featured.flatMap(id => publicProviders.filter(([provider]) => provider === id)), ...publicProviders.filter(([id]) => !featured.includes(id))];
  let filtered = $derived(providers.filter(([id, name]) => `${id} ${name}`.toLowerCase().includes(query.trim().toLowerCase())));
  let options = $derived(expanded || query.trim() ? filtered : filtered.slice(0, 12));
  let plan = $derived(chatgpt.action || chatgpt.account === 'signing_in' ? wb.text.signInWait
    : chatgpt.account === 'connected' ? copy.signedIn : chatgpt.account === 'signed_out' ? copy.needsLogin
    : chatgpt.account === 'needs_consent' ? wb.text.chatGptNeedsConsent : chatgpt.account === 'unavailable' ? copy.unavailable
    : chatgpt.accountError ? copy.unknown : copy.checking);
  function localStatus(id: string) {
    const probe = catalog.states.get(id);
    return !probe ? copy.checking : probe.state === 'ready' ? (wb.client.kind === 'native' ? copy.available : copy.responded) : copy[probe.state];
  }
  function localModels(id: string) {
    const probe = catalog.states.get(id);
    return probe?.state === 'ready' ? `${copy.found.replace('{n}', wb.number(probe.models.length))}${probe.models.length ? ` · ${probe.models.slice(0, 3).map(m => m.name).join(' · ')}` : ''}` : '';
  }
  async function openClaude() {
    if (opening || wb.client.kind !== 'native') return;
    opening = true;
    pageError = false;
    try { await setupRequest(wb.client.call('open_provider_page', { page: 'claude' }), scope.signal, 8000); }
    catch { if (!scope.signal.aborted) pageError = true; }
    finally { opening = false; }
  }
</script>

<div class="found">
  <span class="radio-mark" aria-hidden="true"></span>
  <div><strong>{providerNames.get(provider) ?? provider}</strong>
    <small>{#if provider === chatgptProvider}{wb.text.chatGptPlan} · {plan}{#if chatgpt.activeProfile} · <bdi>{chatgpt.activeProfile.label}</bdi>{/if}
      {:else if isLocalProvider(provider)}{wb.text.local} · {localStatus(provider)}
      {:else}{wb.text.apiKey} · {copy.keyUnverified}{/if}</small>
  </div>
  {#if provider === chatgptProvider && chatgpt.account === 'connected'}
    <button class="control quiet" type="button" onclick={login}>{wb.text.chatGptProfiles}</button>
  {/if}
</div>

<section class="group" aria-labelledby={`${group}-plans`}>
  <h2 id={`${group}-plans`}>{copy.plans}</h2>
  <div class="rows">
    <label class="row">
      <input type="radio" name={group} checked={provider === chatgptProvider} onchange={() => choose(chatgptProvider)} />
      <strong>ChatGPT</strong><small>{wb.text.chatGptPlan}</small><span class={['status', { good: chatgpt.account === 'connected' }]}>{plan}</span>
    </label>
    <div class="row"><span></span><strong>Claude</strong><small>{copy.claudeSite}</small>
      <button class="control website" type="button" disabled={wb.client.kind !== 'native' || opening} onclick={openClaude}>
        {wb.text.claudeOfficialSignIn}<ArrowUpRight size={13} aria-hidden="true" />
      </button>
    </div>
    {#if pageError}<p class="danger-text" role="alert">{wb.text.providerPageError}</p>{/if}
  </div>
</section>
<section class="group" aria-labelledby={`${group}-api`}>
  <h2 id={`${group}-api`}>{wb.text.apiKey}</h2>
  <div><label class="search"><Search size={15} aria-hidden="true" /><input type="search" aria-label={copy.search} placeholder={copy.search} bind:value={query} /></label>
    <div class="chips">
      {#each options as [id, name] (id)}<button type="button" class="chip" aria-pressed={provider === id} onclick={() => choose(id)}>{name}</button>{/each}
      {#if !filtered.length}<span class="factline" role="status">{wb.text.noMatches}</span>{/if}
      {#if !query.trim() && filtered.length > 12}<button class="chip more" type="button" aria-expanded={expanded} onclick={() => (expanded = !expanded)}>{expanded ? copy.fewer : copy.more}</button>{/if}
    </div>
  </div>
</section>
<section class="group" aria-labelledby={`${group}-local`}>
  <h2 id={`${group}-local`}>{wb.text.local}</h2>
  <div class="rows">
    {#each localProviders as [id, name] (id)}
      <label class="row" title={localModels(id)}>
        <input type="radio" name={group} checked={provider === id} onchange={() => choose(id)} />
        <strong>{name} {#if wb.client.kind === 'native'}<span class="port mono">:{defaultPorts[id]}</span>{/if}</strong>
        <small class="model-summary">{localModels(id)}</small><span class={['status', { good: catalog.states.get(id)?.state === 'ready' }]}>{localStatus(id)}</span>
      </label>
    {/each}
  </div>
</section>

<style>
  .found { display:grid; grid-template-columns:18px minmax(0,1fr) auto; align-items:center; gap:14px; padding:12px 20px; min-height:75px; background:var(--surface); border:1px solid var(--cream); border-radius:var(--radius-card); margin-bottom:20px; }
  .found strong { font-size:var(--text-md); font-weight:650; }
  .found small { display:block; margin-top:2px; }
  .found .control { font-size:var(--text-xs); }
  .radio-mark, input[type='radio'] { width:18px; height:18px; margin:0; border-radius:50%; flex:none; }
  .radio-mark { display:grid; place-items:center; border:1px solid var(--cream); }
  .radio-mark::after { content:''; width:8px; height:8px; border-radius:50%; background:var(--cream); }
  .group { display:grid; grid-template-columns:minmax(120px,196px) minmax(0,1fr); gap:24px; padding:12px 0 16px; }
  .group + .group { border-top:1px solid var(--line-soft); }
  h2 { margin-top:8px; color:var(--fg); font-weight:650; font-size:var(--text-base); }
  .row { display:grid; grid-template-columns:16px minmax(100px,160px) minmax(0,1fr) minmax(96px,1fr); align-items:center; min-height:38px; gap:12px; padding:2px 8px; font-size:var(--text-sm); border-radius:var(--radius-control); }
  label.row { cursor:pointer; }
  label.row:hover, label.row:focus-within { background:var(--surface); }
  .row strong { font-weight:600; }
  .row small, small, .port { color:var(--fg-muted); font-size:var(--text-xs); }
  .status { display:flex; align-items:center; gap:6px; color:var(--fg-muted); font-size:var(--text-xs); }
  .status::before { content:''; width:7px; height:7px; border-radius:50%; border:1px solid currentColor; flex:none; }
  .good { color:var(--ok); } .good::before { background:currentColor; }
  .website { justify-self:end; min-height:28px; font-size:var(--text-xs); }
  .model-summary { display:-webkit-box; -webkit-line-clamp:2; line-clamp:2; -webkit-box-orient:vertical; overflow:hidden; overflow-wrap:anywhere; }
  .search { display:flex; align-items:center; gap:8px; height:38px; max-width:446px; border:1px solid var(--line); background:var(--surface); border-radius:var(--radius-control); padding:0 12px; color:var(--fg-muted); }
  .search:focus-within { outline:2px solid var(--cream); }
  .search input { width:100%; min-width:0; color:var(--fg); outline:none; background:transparent; font-size:var(--text-sm); }
  .chips { display:flex; flex-wrap:wrap; gap:6px; margin-top:8px; }
  .chip { min-height:26px; padding:2px 10px; border-radius:var(--radius-control); font-size:var(--text-xs); color:var(--fg-2); background:var(--surface-2); }
  .chip[aria-pressed='true'] { color:var(--on-cream); background:var(--cream); } .chip:hover { text-decoration:underline; }
  .more { background:transparent; color:var(--fg-muted); text-decoration:underline; }
  @media (max-width:1100px) { .group { grid-template-columns:134px minmax(0,1fr); gap:12px; } .row { grid-template-columns:16px minmax(85px,.85fr) minmax(0,1fr) minmax(85px,.8fr); gap:8px; } }
  @media (max-width:850px) { .group { grid-template-columns:minmax(0,1fr); gap:4px; } .found { padding:10px 12px; } .row { padding-inline:4px; } }
</style>
