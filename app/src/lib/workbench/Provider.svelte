<script lang="ts">
  import { Check, KeyRound, Search } from '@lucide/svelte';
  import { onMount } from 'svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, isClaudeToken, type Model, type ModelUse } from './ipc';
  import type { PlanConnections } from './plans.svelte';
  import { accountProviders, customProvider, isLocalProvider, localProviders, modelFirst, publicProviders, recommendedFirst, recommendedFor } from './providers';
  import { signInNotice } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, plans, provider = $bindable('ollama'), method, onChoose, selected, use = null, recommended = null, columns, connection = true, disabled = false, unavailable }: {
    wb: WorkbenchState;
    plans: PlanConnections;
    provider?: string;
    method?: 'local' | 'api';
    onChoose?: (id: string) => void;
    selected?: string;
    /** What the model is for: moru's suggestion for it comes first, and marked while nothing is chosen. */
    use?: ModelUse | null;
    /** One explicit model id recommended for this slot (supersedes `use`); floats to the top with `label`. */
    recommended?: { id: string; label: string } | null;
    columns?: readonly string[];
    connection?: boolean;
    disabled?: boolean;
    /** Why the role cannot take this model, as a short tag; it is shown off and cannot be chosen. */
    unavailable?: (model: Model) => string | null;
  } = $props();
  let query = $state('');
  let usd = $derived(new Intl.NumberFormat(wb.locale, { style: 'currency', currency: 'USD', maximumFractionDigits: 6 }));
  let localDraft = $state.raw<{ provider: string; name: string } | null>(null);
  let keyDraft = $state.raw<{ provider: string; value: string } | null>(null);
  let busy = $state<'key' | 'catalog' | 'server' | null>(null);
  let keyResult = $state.raw<{ provider: string; problem: 'keyError' | 'claudeTokenKey' | null } | null>(null);
  let record = $state.raw<{ provider: string; models?: Model[]; problem?: string } | null>(null);
  let serverDraft = $state.raw<{ url: string; key: string } | null>(null);
  let serverResult = $state.raw<{ saved: true } | { problem: string } | null>(null);
  let providerId = $derived(provider.trim());
  let localModel = $derived(localDraft?.provider === providerId ? localDraft.name : '');
  let current = $derived(record?.provider === providerId ? record : null);
  let plan = $derived(plans.of(providerId));
  let claude = $derived(plan === plans.claude ? plans.claude : null);
  let models = $derived(plan ? plan.models : current?.models);
  let badgeId = $derived.by(() => {
    if (!models) return null;
    if (recommended) {
      const hit = models.find((model) => model.id === recommended.id);
      return hit && !unavailable?.(hit) ? hit.id : null;
    }
    if (use) {
      const hit = recommendedFor(models, use);
      return hit && !unavailable?.(hit) ? hit.id : null;
    }
    return null;
  });
  let badgeLabel = $derived(recommended ? recommended.label : wb.text.recommended);
  let matches = $derived.by(() => {
    const needle = query.trim().toLowerCase();
    const found = needle ? models?.filter(({ id, name }) => id.toLowerCase().includes(needle) || name.toLowerCase().includes(needle)) : models;
    if (!found) return found;
    if (recommended) return badgeId ? modelFirst(found, badgeId) : found;
    return recommendedFirst(found, use);
  });
  let marked = $derived(selected || (!recommended && use && models ? recommendedFor(models, use)?.id : undefined));
  let apiKey = $derived(keyDraft?.provider === providerId ? keyDraft.value : '');
  let local = $derived(isLocalProvider(providerId));
  let managed = $derived(!!plan);
  let custom = $derived(providerId === customProvider);
  let savedServer = $derived(wb.settings?.custom_server ?? '');
  let serverUrl = $derived(serverDraft?.url ?? savedServer);
  let serverKey = $derived(serverDraft?.key ?? '');
  let serverValid = $derived(!serverUrl.trim() || validServer(serverUrl.trim()));
  let validProvider = $derived(local || managed || custom || publicProviders.some(([id]) => id === providerId));
  let locked = $derived(disabled || !!busy);
  onMount(() => { if (onChoose) void listModels(); });

  function setProvider(id: string) {
    provider = id;
    query = '';
    keyDraft = null;
    keyResult = null;
    localDraft = null;
    serverDraft = null;
    serverResult = null;
    record = null;
    if (onChoose) void listModels();
  }

  async function listModels() {
    const id = providerId;
    if (!validProvider || managed || locked || (custom && !savedServer)) return;
    busy = 'catalog';
    record = null;
    try { record = { provider: id, models: await wb.client.call('model_catalog', { provider: id, query: '' }) }; }
    catch (error) { record = { provider: id, problem: errorDetail(error) }; }
    finally { busy = null; }
  }

  async function saveKey() {
    if (!validProvider || wb.client.kind !== 'native' || local || managed || locked || !apiKey.trim()) return;
    const id = providerId;
    const key = apiKey.trim();
    keyDraft = null;
    busy = 'key';
    keyResult = null;
    try { await wb.client.call('set_provider_key', { provider: id, key }); keyResult = { provider: id, problem: null }; }
    catch (error) { keyResult = { provider: id, problem: isClaudeToken(error) ? 'claudeTokenKey' : 'keyError' }; }
    finally { busy = null; }
  }

  /** What the server check in `models::custom_base` accepts. */
  function validServer(text: string): boolean {
    try {
      const url = new URL(text);
      return (url.protocol === 'http:' || url.protocol === 'https:') && !url.username && !url.password && !url.search && !url.hash;
    } catch { return false; }
  }

  async function saveServer(event: SubmitEvent) {
    event.preventDefault();
    if (!custom || locked || !serverValid) return;
    const url = serverUrl.trim();
    const key = serverKey.trim();
    busy = 'server';
    serverResult = null;
    let saved = false;
    try {
      await wb.saveCustomServer(url, key || undefined);
      serverDraft = null;
      serverResult = { saved: true };
      saved = true;
    } catch (error) { serverResult = { problem: errorDetail(error) }; }
    finally { busy = null; }
    if (saved && url && onChoose) void listModels();
  }
</script>

<div class="provider">
  <label class="field-label">{wb.text.provider}
    <select class="field" value={providerId} disabled={locked} onchange={(event) => setProvider(event.currentTarget.value)}>
      {#if method !== 'local' && method !== 'api'}
        {#each accountProviders as [id, name] (id)}<option value={id}>{name}</option>{/each}
      {/if}
      {#if method !== 'api'}
        <optgroup label={wb.text.local}>
          {#each localProviders as [id, name] (id)}<option value={id}>{name}</option>{/each}
        </optgroup>
      {/if}
      {#if method !== 'local'}
        <optgroup label={wb.text.apiKey}>
          {#each publicProviders as [id, name] (id)}<option value={id}>{name}</option>{/each}
          <option value={customProvider}>{wb.text.customServer}</option>
        </optgroup>
      {/if}
    </select>
  </label>

  {#if connection && !local && !managed && !custom}
    {#if wb.client.kind === 'native'}
      <div class="entry-line">
        <label class="field-label">{wb.text.apiKey}
          <input type="password" class="field" autocomplete="off" spellcheck="false" value={apiKey} disabled={locked}
            oninput={(event) => (keyDraft = { provider: providerId, value: event.currentTarget.value })} />
        </label>
        <button type="button" class="control" disabled={locked || !apiKey.trim() || !validProvider} onclick={saveKey}>
          <KeyRound size={15} strokeWidth={1.5} />{busy === 'key' ? wb.text.saving : wb.text.saveKey}
        </button>
      </div>
      {#if keyResult?.provider === providerId}
        {#if keyResult.problem}<Notice text={wb.text} notice={{ title: keyResult.problem }} />
        {:else}<p class="ok-text" role="status">{wb.text.keySaved}</p>{/if}
      {/if}
    {:else}
      <p class="factline">{wb.text.nativeKeyOnly}</p>
    {/if}
  {/if}

  {#if connection && custom}
    <form class="server" onsubmit={saveServer}>
      <label class="field-label">{wb.text.serverUrl}
        <input class="field mono" type="url" inputmode="url" placeholder="https://example.com/v1" autocomplete="off" spellcheck="false"
          value={serverUrl} disabled={locked} aria-invalid={!serverValid || undefined}
          oninput={(event) => (serverDraft = { url: event.currentTarget.value, key: serverKey })} />
      </label>
      <div class="entry-line">
        {#if wb.client.kind === 'native'}
          <label class="field-label">{wb.text.apiKeyOptional}
            <input type="password" class="field" autocomplete="off" spellcheck="false" value={serverKey} disabled={locked}
              oninput={(event) => (serverDraft = { url: serverUrl, key: event.currentTarget.value })} />
          </label>
        {:else}<span></span>{/if}
        <button type="submit" class="control" disabled={locked || !serverValid || (serverUrl.trim() === savedServer && !serverKey.trim())}>
          {busy === 'server' ? wb.text.saving : wb.text.save}
        </button>
      </div>
    </form>
    {#if serverResult}
      {#if 'saved' in serverResult}<p class="ok-text" role="status">{wb.text.saved}</p>
      {:else}<Notice text={wb.text} notice={{ title: 'serverError', detail: serverResult.problem }} />{/if}
    {/if}
  {/if}

  {#if plan}
    {#if onChoose}
      {#if matches}
        <p class="factline"><strong>{!claude ? wb.text.chatGptPlan : claude.billed ? wb.text.claudePerUse : wb.text.claudePlan}</strong>{#if plan.label}<bdi>{plan.label}</bdi>{/if}</p>
        <label class="field-label">{wb.text.modelSearch}<input type="search" class="field" bind:value={query} disabled={locked} /></label>
        {@render modelList(matches)}
      {:else if plan.catalog.state === 'error'}
        <Notice text={wb.text} notice={signInNotice(wb.text, claude ? 'claudeAccountError' : 'chatGptModelsError', plan.catalog.problem)} />
        <div><button class="control" type="button" disabled={locked} onclick={() => plan.refresh()}>{wb.text.refresh}</button></div>
      {:else if plan.catalog.state === 'loading'}
        <p class="factline" role="status">{claude ? wb.text.claudeFinding : wb.text.chatGptModelsLoading}</p>
      {:else}
        <p class="factline">{claude ? wb.text.claudeChooseListed : wb.text.chatGptChooseListed}</p>
      {/if}
    {/if}
  {:else if (onChoose || local) && (!custom || savedServer)}
    <form class="entry-line" onsubmit={(event) => { event.preventDefault(); void listModels(); }}>
      <label class="field-label">{wb.text.modelSearch}<input type="search" class="field" bind:value={query} disabled={locked} /></label>
      <button type="submit" class="control" disabled={locked || !validProvider}><Search size={15} strokeWidth={1.5} />{wb.text.modelList}</button>
    </form>
    {#if busy === 'catalog'}<p class="factline" role="status">{wb.text.loading}</p>{/if}
    {#if current?.problem}<Notice text={wb.text} notice={{ title: 'error', detail: current.problem }} />{/if}
    {#if matches}{@render modelList(matches)}{/if}
    {#if (local || custom) && onChoose}
      <div class="entry-line">
        <label class="field-label">{custom ? wb.text.customModel : wb.text.localName}
          <input class="field mono" value={localModel} oninput={(event) => (localDraft = { provider: providerId, name: event.currentTarget.value })}
            autocomplete="off" spellcheck="false" disabled={locked} />
        </label>
        <button type="button" class="control" disabled={locked || !localModel.trim()}
          onclick={() => onChoose?.(`${providerId}/${localModel.trim()}`)}>{wb.text.useModel}</button>
      </div>
    {/if}
  {/if}
</div>

{#snippet modelList(models: readonly Model[])}
  {#if models.length}
    {#if columns}<div class="model-head" aria-hidden="true"><span>{wb.text.modelId}</span><span>{columns[0]}</span><span>{columns[1]}</span></div>{/if}
    <ul class={['models', { inspector: !!columns }]} aria-label={wb.text.modelList}>
      {#each models as model (model.id)}
        <li>
          {#if onChoose}
            {@const reason = unavailable?.(model) ?? null}
            <button type="button" class="model-choice" disabled={locked || !!reason} aria-pressed={marked === model.id} onclick={() => onChoose?.(model.id)}>
              <span class="model-label">
                <span class="model-name">
                  <strong>{model.name}</strong>
                  {#if !reason && badgeId === model.id}<span class="pill pill-sage model-rec">{badgeLabel}</span>{/if}
                </span>
                {#if model.id !== model.name}<small>{model.id}</small>{/if}
                {#if reason}<em class="reason">{reason}</em>{/if}
              </span>
              {#if columns}
                <small class="numeric">{model.context_tokens == null ? '—' : wb.number(model.context_tokens)}</small>
                <small class="numeric">{model.input_usd_per_m == null || model.output_usd_per_m == null ? '—' : `${usd.format(model.input_usd_per_m)} / ${usd.format(model.output_usd_per_m)}`}</small>
              {/if}
              {#if !columns && selected === model.id}<Check size={15} aria-hidden="true" />{/if}
            </button>
          {:else}
            <span class="model-label"><strong>{model.name}</strong>{#if model.id !== model.name}<small>{model.id}</small>{/if}</span>
          {/if}
        </li>
      {/each}
    </ul>
  {:else}
    <p class="factline" role="status">{wb.text.noModels}</p>
  {/if}
{/snippet}

<style>
  .provider, .server { min-width: 0; display: grid; gap: var(--space-3); }
  .provider { container-type: inline-size; }
  .field-label, .field { min-width: 0; }
  .entry-line { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: var(--space-2); align-items: end; }
  .models { max-height: 196px; overflow: auto; border-block: 1px solid var(--line); }
  .models.inspector {max-height:52vh}
  .model-head,.inspector .model-choice {display:grid;grid-template-columns:minmax(92px,1fr) minmax(48px,.38fr) minmax(78px,.56fr);gap:5px;align-items:center}
  .numeric,.model-head {font-size:var(--text-xs);color:var(--fg-muted);font-variant-numeric:tabular-nums}
  .model-head {padding:6px 0;border-top:1px solid var(--line)} .numeric,.model-head span:not(:first-child) {text-align:end}
  .inspector .model-choice[aria-pressed=true]{box-shadow:inset 2px 0 var(--cream)}
  .models li + li { border-top: 1px solid var(--line-soft); }
  .model-choice { width: 100%; color: var(--fg-2); display: flex; align-items: center; justify-content: space-between; gap: var(--space-2); text-align: start; }
  .model-choice[aria-pressed='true'], .model-choice:hover { background: var(--surface-2); color: var(--cream); }
  .model-choice:focus-visible { outline-offset: -2px; }
  .model-choice :global(svg) { flex: none; margin-inline-end: var(--space-2); }
  .model-label { display: grid; min-width: 0; padding: var(--space-2); overflow-wrap: anywhere; }
  .model-name { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; min-width: 0; }
  .model-rec { padding: 1px 6px; font-size: var(--text-2xs); line-height: 1.45; }
  .model-label strong { font-size: var(--text-sm); font-weight: 600; }
  .model-label small { font: var(--text-xs)/1.45 var(--font-mono); color: var(--fg-muted); }
  .model-label .reason { justify-self: start; padding: 0 5px; border-radius: var(--radius-control); background: var(--surface-2); color: var(--fg-muted); font-size: var(--text-2xs); font-style: normal; }
  .model-choice:disabled { cursor: not-allowed; opacity: .7; }
  @container (max-width: 275px) { .entry-line { grid-template-columns: minmax(0, 1fr); } .entry-line button { justify-self: end; } }
</style>
