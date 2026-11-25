<script lang="ts">
  import { ArrowLeft, ArrowRight, Check, Cpu, KeyRound, Package } from '@lucide/svelte';
  import { onDestroy, tick, untrack } from 'svelte';
  import { ChatGptConnection } from './chatgpt.svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import Notice from './Notice.svelte';
  import Participation from './Participation.svelte';
  import Preferences from './Preferences.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { chatgptProvider, claudeApiProvider, isLocalProvider } from './providers';
  import SetupIllustration from './SetupIllustration.svelte';
  import { setupCopy } from './setupCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const stages = ['community', 'connection', 'models', 'firstTranslation'] as const;
  type Page = typeof stages[number] | 'providerKey';
  type Method = 'local' | 'api' | 'chatgpt';

  let page = $state<Page>('community');
  // Reopening setup starts from the model already assigned, when there is one.
  const initialProvider = untrack(() => wb.settings?.translate_model.split('/')[0] || 'ollama');
  let method = $state<Method>(initialProvider === chatgptProvider ? 'chatgpt' : isLocalProvider(initialProvider) ? 'local' : 'api');
  let provider = $state(initialProvider);
  let welcomeSeen = $state(false);
  const headingId = $props.id();
  const communityId = `${headingId}-community`;
  const exampleId = `${headingId}-example`;
  const chatgpt = untrack(() => new ChatGptConnection(wb.client));
  let stopWatchingChatGpt: (() => void) | undefined;
  onDestroy(() => stopWatchingChatGpt?.());

  let scrollPane = $state<HTMLDivElement>();
  let heading = $state<HTMLHeadingElement>();
  let communityNext = $state<HTMLButtonElement>();
  let copy = $derived(setupCopy[wb.locale]);
  let labels = $derived({
    community: copy.community, connection: copy.connection, models: wb.text.models, firstTranslation: wb.text.firstTranslation,
  });
  let stepIndex = $derived(stages.indexOf(page === 'providerKey' ? 'connection' : page));
  let title = $derived(page === 'community' ? copy.welcome : page === 'providerKey' ? wb.text.providerKey : labels[page]);
  let canAdvance = $derived(!!provider.trim() && (method !== 'chatgpt' || (chatgpt.account === 'connected' && !chatgpt.action)));

  async function go(next: Page) {
    if (page === next) return;
    if (page === 'community') welcomeSeen = true;
    if (next === 'connection' && !stopWatchingChatGpt) stopWatchingChatGpt = chatgpt.mount();
    page = next;
    await tick();
    if (page !== next) return;
    if (scrollPane) scrollPane.scrollTop = 0;
    heading?.focus({ preventScroll: true });
  }

  async function focusCommunityNext() {
    await tick();
    if (page === 'community') communityNext?.focus();
  }

  function back() {
    if (page === 'connection') return go('community');
    if (page === 'providerKey') return go('connection');
    if (page === 'models') return go(method === 'chatgpt' ? 'connection' : 'providerKey');
    if (page === 'firstTranslation') return go('models');
  }

  function chooseConnection(choice: Method, id: string) {
    method = choice;
    provider = id;
  }

  async function scanAttached() {
    wb.dismissSetup();
    await wb.scanSelected();
  }

  async function pickExample() {
    if (await wb.attach(true)) await scanAttached();
  }
</script>

<div class="setup-grid">
  <aside class="setup-rail" aria-label={wb.text.setup}>
    <ol class="stages" role="list">
      {#each stages as stage, index (stage)}
        <li class={{ complete: index < stepIndex }} aria-current={index === stepIndex ? 'step' : undefined}>
          <span class="step-number" aria-hidden="true">
            {#if index < stepIndex}<Check size={14} strokeWidth={1.5} />{:else}{wb.number(index + 1)}{/if}
          </span>
          <span class="step-label">
            {labels[stage]}{#if index < stepIndex}<span class="sr-only"> · {copy.completedStep}</span>{/if}
          </span>
        </li>
      {/each}
    </ol>
  </aside>

  <main class="setup-main" aria-labelledby={headingId}>
    <div class="setup-scroll pane-scroll" bind:this={scrollPane}>
      <div class={['setup-page', { welcome: page === 'community' }]}>
        <div class="setup-content">
          <h1 id={headingId} tabindex="-1" bind:this={heading}>{title}</h1>
          {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
          {#if page === 'community'}
            <section class="community" aria-labelledby={communityId}>
              <div class="actions">
                <h2 id={communityId}>{copy.community}</h2>
                <span class="badge">{copy.optional}</span>
              </div>
              <DiscordAccount {wb} onConnected={focusCommunityNext} />
              <Participation {wb} />
            </section>
          {:else if page === 'connection'}
            <div class="connection-options">
              <div class="stack">
                <ProviderAccounts {wb} {chatgpt} active={method === 'chatgpt'}
                  onChatGpt={() => chooseConnection('chatgpt', chatgptProvider)}
                  onClaudeApi={() => { chooseConnection('api', claudeApiProvider); void go('providerKey'); }} />
              </div>
              <div class="stack">
                <label class="choice record-card">
                  <input type="radio" name="method" value="local" bind:group={method} onchange={() => (provider = 'ollama')} />
                  <Cpu size={18} strokeWidth={1.5} aria-hidden="true" />
                  <span><strong>{wb.text.local}</strong><small>Ollama · LM Studio · vLLM</small></span>
                </label>
                <label class="choice record-card">
                  <input type="radio" name="method" value="api" bind:group={method} onchange={() => (provider = 'openrouter')} />
                  <KeyRound size={18} strokeWidth={1.5} aria-hidden="true" />
                  <span><strong>{wb.text.apiKey}</strong><small>OpenRouter · OpenAI · Gemini · DeepSeek</small></span>
                </label>
              </div>
            </div>
          {:else if page === 'providerKey'}
            <div class="record-card"><Provider {wb} {chatgpt} bind:provider method={method === 'local' ? 'local' : 'api'} /></div>
          {:else if page === 'models'}
            {#if wb.settings}
              <Preferences {wb} connection={chatgpt} settings={wb.settings} mode="models" initialProvider={provider} first
                done={() => { if (page === 'models') void go('firstTranslation'); }} />
            {:else}
              <p class="factline" role="status">{wb.text.loading}</p>
            {/if}
          {:else}
            <div class="pack-options">
              <LauncherPicker {wb} onSelect={scanAttached} />
              <section class="record-card example-card" aria-labelledby={exampleId}>
                <div class="actions">
                  <span class="example-icon"><Package size={18} strokeWidth={1.5} aria-hidden="true" /></span>
                  <h2 id={exampleId}>{wb.text.example}</h2>
                </div>
                <div class="example-line">
                  <span>{wb.text.source}</span>
                  <bdi class="mono name-original" lang="en">Copper Hammer</bdi>
                </div>
                <p class="factline">{wb.text.exampleNotPublic}</p>
              </section>
            </div>
          {/if}
        </div>
        {#if page === 'community'}
          <div class="welcome-illustration"><SetupIllustration animate={!welcomeSeen} /></div>
        {/if}
      </div>
    </div>

    <footer class="setup-footer">
      <div class="actions">
        {#if page !== 'community'}
          <button type="button" class="control quiet" disabled={wb.attaching} onclick={back}>
            <ArrowLeft size={15} strokeWidth={1.5} aria-hidden="true" />{wb.text.previous}
          </button>
        {/if}
        <button type="button" class="control quiet" onclick={() => wb.dismissSetup()} disabled={wb.attaching}>{wb.text.later}</button>
      </div>
      {#if page === 'community'}
        <button type="button" class={['control', { primary: !!wb.account || !wb.webOrigin }]} bind:this={communityNext}
          onclick={() => go('connection')}>
          {wb.account ? copy.continueToModels : copy.skipSignIn}
          <ArrowRight size={15} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {:else if page === 'connection' || page === 'providerKey'}
        <button type="button" class="control primary" disabled={!canAdvance}
          onclick={() => go(page === 'connection' && method !== 'chatgpt' ? 'providerKey' : 'models')}>
          {wb.text.next}<ArrowRight size={15} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {:else if page === 'firstTranslation'}
        <button type="button" class="control primary" disabled={wb.attaching || wb.scanning} onclick={pickExample}>
          {wb.text.chooseExample}<ArrowRight size={15} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {/if}
    </footer>
  </main>
</div>

<style>
  .setup-grid {
    display: grid;
    grid-template-columns: clamp(148px, 18vw, var(--app-sidebar)) minmax(0, 1fr);
    min-height: 0;
  }
  .setup-rail {
    overflow: auto;
    padding: var(--space-8) var(--space-3);
    border-inline-end: 1px solid var(--line);
    background: var(--bg-deep);
  }
  .stages { display: grid; gap: var(--space-1); }
  .stages li {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    align-items: center;
    gap: var(--space-3);
    padding: var(--space-2);
    border-radius: var(--radius-control);
    color: var(--fg-muted);
  }
  .stages li[aria-current] { background: var(--surface); color: var(--fg); font-weight: 600; }
  .step-number {
    display: grid;
    place-items: center;
    inline-size: 28px;
    block-size: 28px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-control);
    font-family: var(--font-mono);
    font-size: var(--text-xs);
  }
  .stages [aria-current] .step-number { border-color: var(--cream); color: var(--cream); }
  .complete .step-number { border-color: var(--sage-soft); background: var(--sage-soft); color: var(--ok); }
  .step-label { overflow-wrap: anywhere; }
  .setup-main {
    --setup-gutter: clamp(var(--space-4), 4vw, var(--space-10));
    display: grid;
    grid-template-rows: minmax(0, 1fr) auto;
    min-height: 0;
    min-width: 0;
  }
  .setup-scroll { scrollbar-gutter: stable; }
  .setup-page { max-width: 1120px; margin-inline: auto; padding: var(--space-10) var(--setup-gutter); }
  .setup-content { display: grid; min-width: 0; align-content: start; gap: var(--space-6); }
  .setup-page.welcome {
    display: grid;
    min-height: 100%;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.15fr);
    align-content: center;
    align-items: center;
    gap: clamp(var(--space-5), 4vw, var(--space-12));
  }
  .welcome .setup-content { gap: var(--space-8); }
  h1 {
    width: fit-content;
    font-size: var(--text-2xl);
    font-weight: 650;
    letter-spacing: var(--tracking-display);
    line-height: var(--leading-tight);
  }
  .welcome h1 { font-size: clamp(var(--text-2xl), 3.1vw, var(--text-3xl)); }
  .community { display: grid; gap: var(--space-3); }
  h2 { font-size: var(--text-md); font-weight: 650; }
  .connection-options, .pack-options { display: grid; align-items: start; gap: var(--space-4); }
  .connection-options { grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); }
  .pack-options { grid-template-columns: minmax(0, 1.25fr) minmax(0, 1fr); }
  .choice { display: flex; align-items: start; gap: var(--space-3); cursor: pointer; }
  .choice:has(input:checked) { border-color: var(--cream); }
  .choice input { flex: none; margin-block-start: 3px; }
  .choice small { display: block; margin-block-start: var(--space-1); color: var(--fg-muted); }
  .example-card { display: grid; gap: var(--space-4); padding: var(--space-4); }
  .example-icon {
    display: grid;
    place-items: center;
    width: 32px;
    height: 32px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--cream-soft);
    color: var(--cream);
  }
  .example-line {
    display: grid;
    gap: var(--space-1);
    padding: var(--space-3);
    border: 1px solid var(--line-soft);
    border-radius: var(--radius-control);
    background: var(--bg-deep);
  }
  .example-line span { color: var(--fg-muted); font-size: var(--text-xs); }
  .setup-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--space-2) var(--space-5);
    border-top: 1px solid var(--line);
    padding: var(--space-3) var(--setup-gutter);
  }
  .setup-footer .control { min-height: 36px; }
  .setup-footer > .control { margin-inline-start: auto; }

  @media (max-width: 900px) {
    .connection-options, .pack-options { grid-template-columns: minmax(0, 1fr); }
  }
  @media (max-width: 760px) {
    .setup-grid { grid-template-columns: minmax(0, 1fr); grid-template-rows: auto minmax(0, 1fr); }
    .setup-rail { padding: var(--space-2) var(--space-3); border-inline-end: 0; border-bottom: 1px solid var(--line); }
    .stages { grid-template-columns: repeat(4, minmax(0, 1fr)); }
    .stages li { justify-items: center; grid-template-columns: 1fr; gap: var(--space-1); text-align: center; font-size: var(--text-xs); }
    .setup-page.welcome { grid-template-columns: minmax(0, 1fr); align-content: start; }
    .welcome-illustration { max-width: 440px; }
  }
  @media (max-width: 760px), (max-height: 620px) {
    .setup-page { padding-block: var(--space-6); }
    .welcome .setup-content { gap: var(--space-5); }
  }
</style>
