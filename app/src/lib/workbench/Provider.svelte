<script lang="ts">
  import { KeyRound, Search } from '@lucide/svelte';
  import type { ChatGptConnection } from './chatgpt.svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, type Model } from './ipc';
  import { chatgptProvider, isLocalProvider, localProviders, publicProviders } from './providers';
  import type { WorkbenchState } from './state.svelte';

  let { wb, chatgpt, provider = $bindable('ollama'), method, onChoose, connection = true, disabled = false }: {
    wb: WorkbenchState;
    chatgpt: ChatGptConnection;
    provider?: string;
    method?: 'local' | 'api';
    onChoose?: (id: string) => void;
    connection?: boolean;
    disabled?: boolean;
  } = $props();
  const options = $props.id();
  let query = $state('');
  let localModel = $state('');
  let keyDraft = $state.raw<{ provider: string; value: string } | null>(null);
  let busy = $state<'key' | 'catalog' | null>(null);
  let keyResult = $state.raw<{ provider: string; saved: boolean } | null>(null);
  let record = $state.raw<{ provider: string; models?: Model[]; problem?: string } | null>(null);
  let providerId = $derived(provider.trim());
  let current = $derived(record?.provider === providerId ? record : null);
  let apiKey = $derived(keyDraft?.provider === providerId ? keyDraft.value : '');
  let local = $derived(isLocalProvider(providerId));
  let managed = $derived(providerId === chatgptProvider);
  let validProvider = $derived(/^[a-z0-9_.-]+$/.test(providerId));
  let locked = $derived(disabled || !!busy);

  async function listModels() {
    const id = providerId;
    if (!validProvider || managed || locked) return;
    busy = 'catalog';
    record = null;
    try { record = { provider: id, models: await wb.client.call('model_catalog', { provider: id, query: query.trim() }) }; }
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
    try { await wb.client.call('set_provider_key', { provider: id, key }); keyResult = { provider: id, saved: true }; }
    catch { keyResult = { provider: id, saved: false }; }
    finally { busy = null; }
  }
</script>

<div class="provider stack">
  <label class="field-label">
    {wb.text.provider}
    {#if method === 'local'}
      <select class="field" bind:value={provider} disabled={locked}>
        {#each localProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </select>
    {:else}
      <input list={options} class="field mono" bind:value={provider} autocomplete="off" spellcheck="false" disabled={locked}
        oninput={() => { keyDraft = null; keyResult = null; }} />
      <datalist id={options}>
        {#if method !== 'api'}
          <option value={chatgptProvider}>ChatGPT</option>
          {#each localProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}
        {/if}
        {#each publicProviders as [id, label] (id)}<option value={id}>{label}</option>{/each}
      </datalist>
    {/if}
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
      {#if chatgpt.models}
        <p class="factline"><strong>{wb.text.chatGptPlan}</strong>{#if chatgpt.activeProfile}<bdi>{chatgpt.activeProfile.label}</bdi>{/if}</p>
        {@render modelList(chatgpt.models)}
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
    <div class="entry-line">
      <label class="field-label">{wb.text.modelSearch}<input class="field" bind:value={query} disabled={locked} /></label>
      <button type="button" class="control" disabled={locked || !validProvider} onclick={listModels}><Search size={15} strokeWidth={1.5} />{wb.text.modelList}</button>
    </div>
    {#if busy === 'catalog'}<p class="factline" role="status">{wb.text.loading}</p>{/if}
    {#if current?.problem}<Notice text={wb.text} notice={{ title: 'error', detail: current.problem }} />{/if}
    {#if current?.models}{@render modelList(current.models)}{/if}
    {#if local && onChoose}
      <div class="entry-line">
        <label class="field-label">{wb.text.localName}
          <input class="field mono" bind:value={localModel} autocomplete="off" spellcheck="false" disabled={locked} />
        </label>
        <button type="button" class="control" disabled={locked || !localModel.trim()}
          onclick={() => onChoose?.(`${providerId}/${localModel.trim()}`)}>{wb.text.useModel}</button>
      </div>
    {/if}
  {/if}
</div>

{#snippet modelList(models: readonly Model[])}
  {#if models.length}
    <ul class="models">
      {#each models as model (model.id)}
        <li>
          {#if onChoose}
            <button type="button" class="side-action model-choice" disabled={locked} onclick={() => onChoose?.(model.id)}>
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
{/snippet}

<style>
  .entry-line { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; align-items: end; }
  .models { max-height: 172px; overflow: auto; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--bg-deep); }
  .models li + li { border-top: 1px solid var(--line); }
  .models li { min-width: 0; padding: 3px 6px; }
  .models .mono { font-size: var(--text-xs); }
  .model-choice { flex-wrap: wrap; }
</style>
