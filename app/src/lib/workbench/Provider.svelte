<script lang="ts">
  import { KeyRound, Search } from '@lucide/svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, type Model } from './ipc';
  import { isLocalProvider, localProviders, publicProviders } from './providers';
  import type { WorkbenchState } from './state.svelte';

  let { wb, provider = $bindable('ollama'), method, onChoose, connection = true }: {
    wb: WorkbenchState;
    provider?: string;
    method?: 'local' | 'api';
    onChoose?: (id: string) => void;
    connection?: boolean;
  } = $props();
  const options = $props.id();
  let query = $state('');
  let localModel = $state('');
  let apiKey = $state('');
  let busy = $state<'key' | 'catalog' | null>(null);
  let keySaved = $state(false);
  let keyError = $state(false);
  let problem = $state<string | null>(null);
  let record = $state.raw<{ provider: string; models: Model[] } | null>(null);
  let models = $derived(record?.provider === provider.trim() ? record.models : null);
  let local = $derived(isLocalProvider(provider.trim()));
  let validProvider = $derived(/^[a-z0-9_.-]+$/.test(provider.trim()));

  async function listModels() {
    const id = provider.trim();
    if (!validProvider || busy) return;
    busy = 'catalog';
    record = null;
    problem = null;
    try { record = { provider: id, models: await wb.client.call('model_catalog', { provider: id, query: query.trim() }) }; }
    catch (error) { problem = errorDetail(error); }
    finally { busy = null; }
  }

  async function saveKey() {
    if (!validProvider || wb.client.kind !== 'native' || local || busy || !apiKey.trim()) return;
    const key = apiKey.trim();
    apiKey = '';
    busy = 'key';
    keySaved = false;
    keyError = false;
    try { await wb.client.call('set_provider_key', { provider: provider.trim(), key }); keySaved = true; }
    catch { keyError = true; }
    finally { busy = null; }
  }
</script>

<div class="provider stack">
  <label class="field-label">
    {wb.text.provider}
    {#if method === 'local'}
      <select class="field" bind:value={provider} disabled={Boolean(busy)}>
        {#each localProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    {:else}
      <input list={options} class="field mono" bind:value={provider} autocomplete="off" spellcheck="false" disabled={Boolean(busy)}
        oninput={() => { apiKey = ''; keySaved = false; keyError = false; problem = null; }} />
      <datalist id={options}>
        {#if method !== 'api'}{#each localProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}{/if}
        {#each publicProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </datalist>
    {/if}
  </label>

  {#if connection && !local}
    {#if wb.client.kind === 'native'}
      <div class="entry-line">
        <label class="field-label">{wb.text.apiKey}
          <input type="password" class="field" autocomplete="off" spellcheck="false" bind:value={apiKey} disabled={Boolean(busy)} />
        </label>
        <button type="button" class="control" disabled={Boolean(busy) || !apiKey.trim() || !validProvider} onclick={saveKey}>
          <KeyRound size={15} strokeWidth={1.5} />{busy === 'key' ? wb.text.saving : wb.text.saveKey}
        </button>
      </div>
      {#if keySaved}<p class="ok-text" role="status">{wb.text.keySaved}</p>{/if}
      {#if keyError}<Notice text={wb.text} notice={{ title: 'keyError' }} />{/if}
    {:else}
      <p class="factline">{wb.text.nativeKeyOnly}</p>
    {/if}
  {/if}

  {#if onChoose || local}
    <div class="entry-line">
      <label class="field-label">{wb.text.modelSearch}<input class="field" bind:value={query} disabled={Boolean(busy)} /></label>
      <button type="button" class="control" disabled={Boolean(busy) || !validProvider} onclick={listModels}><Search size={15} strokeWidth={1.5} />{wb.text.modelList}</button>
    </div>
    {#if busy === 'catalog'}<p class="factline" role="status">{wb.text.loading}</p>{/if}
    {#if problem}<Notice text={wb.text} notice={{ title: 'error', detail: problem }} />{/if}
    {#if models}
      {#if models.length}
        <ul class="models">
          {#each models as model (model.id)}
            <li>
              {#if onChoose}
                <button type="button" class="side-action" onclick={() => onChoose?.(model.id)}>
                  <span class="name-original min-w-0 flex-1">{model.name}</span><span class="mono subtle">{model.id}</span>
                </button>
              {:else}
                <span class="name-original">{model.name}</span> <span class="mono subtle">{model.id}</span>
              {/if}
            </li>
          {/each}
        </ul>
      {:else}
        <p class="factline" role="status">{wb.text.noModels}</p>
      {/if}
    {/if}
    {#if local && onChoose}
      <div class="entry-line">
        <label class="field-label">{wb.text.localName}
          <input class="field mono" bind:value={localModel} autocomplete="off" spellcheck="false" disabled={Boolean(busy)} />
        </label>
        <button type="button" class="control" disabled={Boolean(busy) || !localModel.trim()}
          onclick={() => onChoose?.(`${provider.trim()}/${localModel.trim()}`)}>{wb.text.useModel}</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .entry-line { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; align-items: end; }
  .models { max-height: 172px; overflow: auto; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--bg-deep); }
  .models li + li { border-top: 1px solid var(--line); }
  .models li { min-width: 0; padding: 3px 6px; }
  .models .mono { font-size: var(--text-xs); }
</style>
