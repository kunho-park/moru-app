<script lang="ts">
  import { ArrowRight, Check, Cpu, FolderOpen, KeyRound, Package } from '@lucide/svelte';
  import { onMount, untrack } from 'svelte';
  import { ChatGptConnection } from './chatgpt.svelte';
  import Notice from './Notice.svelte';
  import Preferences from './Preferences.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { chatgptProvider, claudeApiProvider } from './providers';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let page = $state(0);
  let method = $state<'local' | 'api' | 'chatgpt'>('local');
  let provider = $state('ollama');
  const stages = ['connection', 'providerKey', 'models', 'firstTranslation'] as const;
  const chatgpt = untrack(() => new ChatGptConnection(wb.client));
  onMount(() => chatgpt.mount());
  let canAdvance = $derived(!!provider.trim() && (method !== 'chatgpt' || (chatgpt.account === 'connected' && !chatgpt.action)));

  function useChatGpt() {
    method = 'chatgpt';
    provider = chatgptProvider;
  }

  function useClaudeApi() {
    method = 'api';
    provider = claudeApiProvider;
    page = 1;
  }

  async function pick(example: boolean) {
    if (!(await wb.attach(example))) return;
    wb.dismissSetup();
    await wb.scanSelected();
  }
</script>

<div class="setup-grid">
  <aside aria-label={wb.text.setup}>
    <ol>
      {#each stages as stage, index (stage)}
        <li aria-current={index === page ? 'step' : undefined}>
          <span class="step-number">{#if index < page}<Check size={13} strokeWidth={1.5} />{:else}{wb.number(index + 1)}{/if}</span>
          <span>{wb.text[stage]}</span>
        </li>
      {/each}
    </ol>
  </aside>
  <main class="setup-main">
    <div class="setup-body pane-scroll">
      <h1>{wb.text[stages[page] ?? 'setup']}</h1>
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
      {#if page === 0}
        <div class="stack">
          <ProviderAccounts {wb} {chatgpt} active={method === 'chatgpt'} onChatGpt={useChatGpt} onClaudeApi={useClaudeApi} />
          <label class="choice record-card">
            <input type="radio" name="method" value="local" bind:group={method} onchange={() => (provider = 'ollama')} />
            <Cpu size={18} strokeWidth={1.5} />
            <span><strong>{wb.text.local}</strong><small>Ollama · LM Studio · vLLM</small></span>
          </label>
          <label class="choice record-card">
            <input type="radio" name="method" value="api" bind:group={method} onchange={() => (provider = 'openrouter')} />
            <KeyRound size={18} strokeWidth={1.5} />
            <span><strong>{wb.text.apiKey}</strong><small>OpenRouter · OpenAI · Gemini · DeepSeek</small></span>
          </label>
        </div>
      {:else if page === 1}
        <div class="record-card"><Provider {wb} {chatgpt} bind:provider method={method === 'local' ? 'local' : 'api'} /></div>
      {:else if page === 2 && wb.settings}
        <Preferences {wb} connection={chatgpt} settings={wb.settings} mode="models" initialProvider={provider} first done={() => (page = 3)} />
      {:else if page === 3}
        <div class="stack">
          <div class="choice record-card">
            <Package size={18} strokeWidth={1.5} />
            <span><strong>{wb.text.example}</strong><small>{wb.text.exampleNotPublic}</small></span>
            <button class="control primary" type="button" disabled={wb.attaching} onclick={() => pick(true)}>{wb.text.chooseExample}</button>
          </div>
          <div class="choice record-card">
            <FolderOpen size={18} strokeWidth={1.5} />
            <span><strong>{wb.text.folder}</strong></span>
            <button class="control" type="button" disabled={wb.attaching} onclick={() => pick(false)}>{wb.text.chooseFolder}</button>
          </div>
          {#if wb.webOrigin}
            <div><button type="button" class="control quiet" onclick={() => wb.joinDiscord()}>{wb.text.joinDiscord}</button></div>
          {/if}
        </div>
      {/if}
    </div>
    <div class="setup-footer actions justify-between">
      <button type="button" class="control quiet" onclick={() => wb.dismissSetup()} disabled={wb.attaching}>{wb.text.later}</button>
      <div class="actions">
        {#if page > 0}<button type="button" class="control quiet" disabled={wb.attaching} onclick={() => (page = page === 2 && method === 'chatgpt' ? 0 : page - 1)}>{wb.text.previous}</button>{/if}
        {#if page < 2}<button type="button" class="control primary" disabled={!canAdvance} onclick={() => (page = method === 'chatgpt' ? 2 : page + 1)}>{wb.text.next}<ArrowRight size={15} strokeWidth={1.5} /></button>{/if}
      </div>
    </div>
  </main>
</div>

<style>
  .setup-grid { display: grid; grid-template-columns: min(var(--app-sidebar), 27vw) minmax(0, 1fr); min-height: 0; }
  aside { padding: 24px 12px; border-inline-end: 1px solid var(--line); background: var(--bg-deep); }
  ol { display: grid; gap: 4px; }
  li { display: flex; align-items: center; gap: 8px; padding: 8px; border-radius: var(--radius-control); color: var(--fg-muted); }
  li[aria-current] { background: var(--surface); color: var(--fg); }
  .step-number { flex: none; display: grid; place-items: center; width: 24px; height: 24px; border: 1px solid var(--line-strong); border-radius: 50%; font-variant-numeric: tabular-nums; }
  li[aria-current] .step-number { border-color: var(--cream); color: var(--cream); }
  .setup-main { display: flex; flex-direction: column; min-height: 0; }
  .setup-body { display: grid; gap: 20px; align-content: start; flex: 1; width: min(100%, 840px); padding: 32px 40px; }
  h1 { margin: 0; font-size: var(--text-2xl); font-weight: 650; }
  .choice { display: flex; align-items: center; flex-wrap: wrap; gap: 12px; }
  .choice:has(input:checked) { border-color: var(--cream); }
  label.choice { cursor: pointer; }
  .choice span { flex: 1; min-width: 120px; }
  .choice small { display: block; color: var(--fg-muted); }
  .setup-footer { padding: 12px 32px; border-top: 1px solid var(--line); }
  @media (max-width: 620px) {
    .setup-grid { grid-template-columns: 54px minmax(0, 1fr); }
    aside { padding-inline: 6px; }
    li { justify-content: center; padding-inline: 0; }
    li span:not(.step-number) { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
    .setup-body, .setup-footer { padding-inline: 16px; }
  }
</style>
