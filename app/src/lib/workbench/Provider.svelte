<script lang="ts">
  import { Check, KeyRound, Search } from '@lucide/svelte';
  import type { ChatGptConnection } from './chatgpt.svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, type Model } from './ipc';
  import { chatgptProvider, isLocalProvider, localProviders, publicProviders } from './providers';
  import type { WorkbenchState } from './state.svelte';

  let { wb, chatgpt, provider = $bindable('ollama'), method, onChoose, selected, connection = true, disabled = false }: {
    wb: WorkbenchState;
    chatgpt: ChatGptConnection;
    provider?: string;
    method?: 'local' | 'api';
    onChoose?: (id: string) => void;
    selected?: string;
    connection?: boolean;
    disabled?: boolean;
  } = $props();
  let query = $state('');
  let localDraft = $state.raw<{ provider: string; name: string } | null>(null);
  let keyDraft = $state.raw<{ provider: string; value: string } | null>(null);
  let busy = $state<'key' | 'catalog' | null>(null);
  let keyResult = $state.raw<{ provider: string; saved: boolean } | null>(null);
  let record = $state.raw<{ provider: string; query: string; models?: Model[]; problem?: string } | null>(null);
  let providerId = $derived(provider.trim());
  let localModel = $derived(localDraft?.provider === providerId ? localDraft.name : '');
  let current = $derived(record?.provider === providerId && record.query === query.trim() ? record : null);
  let apiKey = $derived(keyDraft?.provider === providerId ? keyDraft.value : '');
  let local = $derived(isLocalProvider(providerId));
  let managed = $derived(providerId === chatgptProvider);
  let validProvider = $derived(local || managed || publicProviders.some(([id]) => id === providerId));
  let locked = $derived(disabled || !!busy);
  let managedModels = $derived.by(() => {
    const all = chatgpt.models;
    if (!all || !query.trim()) return all;
    const needle = query.trim().toLowerCase();
    return all.filter(({ id, name }) => id.toLowerCase().includes(needle) || name.toLowerCase().includes(needle));
  });

  function setProvider(id: string) {
    provider = id;
    query = '';
    keyDraft = null;
    keyResult = null;
    localDraft = null;
    record = null;
  }

  async function listModels() {
    const id = providerId;
    if (!validProvider || managed || locked) return;
    busy = 'catalog';
    record = null;
    const search = query.trim();
    try { record = { provider: id, query: search, models: await wb.client.call('model_catalog', { provider: id, query: search }) }; }
    catch (error) { record = { provider: id, query: search, problem: errorDetail(error) }; }
    finally { busy = null; }
  }

  async function saveKey() {
    if (!validProvider || wb.client.kind !== 'native' || local || managed || locked || !apiKey.trim()) return;
    const id = providerId;
    const key = apiKey.trim();
    keyDraft = null;
    busy = 'key';
    keyResult = null;
    try { await wb.client.call('set_provider_key', { provider: id, key }); keyResult = { provider: id, saved: true }; }
    catch { keyResult = { provider: id, saved: false }; }
    finally { busy = null; }
  }
</script>

<div class="provider">
  <label class="field-label">{wb.text.provider}
    <select class="field" value={providerId} disabled={locked} onchange={(event) => setProvider(event.currentTarget.value)}>
      {#if method !== 'local' && method !== 'api'}<option value={chatgptProvider}>ChatGPT</option>{/if}
      {#if method !== 'api'}
        <optgroup label={wb.text.local}>
          {#each localProviders as [id, name] (id)}<option value={id}>{name}</option>{/each}
        </optgroup>
      {/if}
      {#if method !== 'local'}
        <optgroup label={wb.text.apiKey}>
          {#each publicProviders as [id, name] (id)}<option value={id}>{name}</option>{/each}
        </optgroup>
      {/if}
    </select>
  </label>

  {#if connection && !local && !managed}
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
        {#if keyResult.saved}<p class="ok-text" role="status">{wb.text.keySaved}</p>
        {:else}<Notice text={wb.text} notice={{ title: 'keyError' }} />{/if}
      {/if}
    {:else}
      <p class="factline">{wb.text.nativeKeyOnly}</p>
    {/if}
  {/if}

  {#if managed}
    {#if onChoose}
      {#if managedModels}
        <p class="factline"><strong>{wb.text.chatGptPlan}</strong>{#if chatgpt.activeProfile}<bdi>{chatgpt.activeProfile.label}</bdi>{/if}</p>
        <label class="field-label">{wb.text.modelSearch}<input type="search" class="field" bind:value={query} disabled={locked} /></label>
        {@render modelList(managedModels)}
      {:else if chatgpt.catalog.state === 'error'}
        <Notice text={wb.text} notice={{ title: 'chatGptModelsError' }} />
        <div><button class="control" type="button" disabled={locked} onclick={() => chatgpt.refresh()}>{wb.text.refresh}</button></div>
      {:else if chatgpt.catalog.state === 'loading'}
        <p class="factline" role="status">{wb.text.chatGptModelsLoading}</p>
      {:else}
        <p class="factline">{wb.text.chatGptChooseListed}</p>
      {/if}
    {/if}
  {:else if onChoose || local}
    <form class="entry-line" onsubmit={(event) => { event.preventDefault(); void listModels(); }}>
      <label class="field-label">{wb.text.modelSearch}<input type="search" class="field" bind:value={query} disabled={locked} /></label>
      <button type="submit" class="control" disabled={locked || !validProvider}><Search size={15} strokeWidth={1.5} />{wb.text.modelList}</button>
    </form>
    {#if busy === 'catalog'}<p class="factline" role="status">{wb.text.loading}</p>{/if}
    {#if current?.problem}<Notice text={wb.text} notice={{ title: 'error', detail: current.problem }} />{/if}
    {#if current?.models}{@render modelList(current.models)}{/if}
    {#if local && onChoose}
      <div class="entry-line">
        <label class="field-label">{wb.text.localName}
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
    <ul class="models" aria-label={wb.text.modelList}>
      {#each models as model (model.id)}
        <li>
          {#if onChoose}
            <button type="button" class="model-choice" disabled={locked} aria-pressed={selected === model.id} onclick={() => onChoose?.(model.id)}>
              <span class="model-label"><strong>{model.name}</strong>{#if model.id !== model.name}<small>{model.id}</small>{/if}</span>
              {#if selected === model.id}<Check size={15} aria-hidden="true" />{/if}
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
  .provider { min-width: 0; container-type: inline-size; display: grid; gap: var(--space-3); }
  .field-label, .field { min-width: 0; }
  .entry-line { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: var(--space-2); align-items: end; }
  .models { max-height: 196px; overflow: auto; border-block: 1px solid var(--line); }
  .models li + li { border-top: 1px solid var(--line-soft); }
  .model-choice { width: 100%; color: var(--fg-2); display: flex; align-items: center; justify-content: space-between; gap: var(--space-2); text-align: start; }
  .model-choice[aria-pressed='true'], .model-choice:hover { background: var(--surface-2); color: var(--cream); }
  .model-choice:focus-visible { outline-offset: -2px; }
  .model-choice :global(svg) { flex: none; margin-inline-end: var(--space-2); }
  .model-label { display: grid; min-width: 0; padding: var(--space-2); overflow-wrap: anywhere; }
  .model-label strong { font-size: var(--text-sm); font-weight: 600; }
  .model-label small { font: var(--text-xs)/1.45 var(--font-mono); color: var(--fg-muted); }
  @container (max-width: 275px) { .entry-line { grid-template-columns: minmax(0, 1fr); } .entry-line button { justify-self: end; } }
</style>
