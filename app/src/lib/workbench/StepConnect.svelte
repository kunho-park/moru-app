<script lang="ts">
  import { Check, CircleAlert, Copy, ExternalLink, KeyRound, LoaderCircle, RefreshCw, Server } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow } from './flow';
  import { aiDisplayName, flowCopy, fmt, problemText, signInCauseText, withInstrument } from './flowCopy';
  import { aiBillingNote, aiStateLabel, connectPrimaryAction, visibleConnections } from './flowView';
  import type { Locale } from './ipc';
  import { customProvider, providerName, publicProviders } from './providers';
  import RawError from './RawError.svelte';

  let { flow, locale, onToast }: { flow: Flow; locale: Locale; onToast?: (msg: string) => void } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let connect = $derived(flow.connect);
  let items = $derived(visibleConnections(connect.found));
  let apiMode = $state(false);
  let apiProvider = $state('openrouter');
  let apiKey = $state('');
  let serverUrl = $state('');
  let selectedProvider = $state<string | null>(null);

  let showApiForm = $derived(apiMode || connect.trying !== null);
  let primary = $derived(connectPrimaryAction(connect, t, showApiForm, locale));
  let readyItems = $derived(items.filter((item) => item.state === 'ready'));
  let activeProvider = $derived(selectedProvider ?? connect.using ?? readyItems[0]?.provider ?? null);

  let headline = $derived.by(() => {
    if (connect.signIn) {
      if (connect.signIn.step === 'opening' || connect.signIn.step === 'browser') return t.connectBrowserTitle;
      if (connect.signIn.step === 'device') return t.connectCodeTitle;
      if (connect.signIn.step === 'cancelled') return t.connectCancelledTitle;
      if (connect.signIn.cause === 'not-eligible') return t.connectPlanSmallTitle;
      return t.connectFailedTitle;
    }
    if (connect.trying) return connect.trying.problem ? t.connectKeyRefusedTitle : t.connectKeyTryingTitle;
    return t.connectTitle;
  });

  let subtitle = $derived.by(() => {
    if (connect.signIn) {
      if (connect.signIn.step === 'opening' || connect.signIn.step === 'browser') return t.connectBrowserSub;
      if (connect.signIn.step === 'device') return t.connectCodeSub;
      if (connect.signIn.step === 'cancelled') return t.connectNoneSub;
      return signInCauseText(connect.signIn.cause, t, base);
    }
    if (connect.trying) {
      return connect.trying.problem ? problemText(connect.trying.problem.code, t) : t.connectKeyTryingTitle;
    }
    if (connect.found === null) return t.connectLooking;
    const firstReady = readyItems[0];
    if (!firstReady) return t.connectNoneSub;
    if (firstReady.kind === 'key') return t.connectOrgSub;
    return null;
  });

  let emblemTone = $derived<'default' | 'sage' | 'warn' | 'info'>(
    connect.signIn?.step === 'failed' || connect.trying?.problem ? 'warn'
      : connect.signIn?.step === 'opening' || connect.signIn?.step === 'browser' || connect.signIn?.step === 'device' || connect.trying ? 'info'
      : readyItems.length > 0 ? 'sage'
      : 'default'
  );

  let chosenReady = $derived(readyItems.find((item) => item.provider === activeProvider) ?? readyItems[0] ?? null);
  let leftCtaLabel = $derived.by(() => {
    if (connect.signIn || showApiForm || !chosenReady) return primary.kind === 'looking' ? t.connectLooking : primary.label;
    const labelName = chosenReady.provider === 'claude-code' && chosenReady.kind === 'key' && chosenReady.account
      ? chosenReady.account
      : aiDisplayName(chosenReady.provider, t, providerName);
    return fmt(t.startWithAi, { name: withInstrument(labelName, locale) });
  });

  let apiValid = $derived(
    apiProvider === customProvider ? Boolean(serverUrl.trim()) : Boolean(apiKey.trim())
  );

  function runPrimary() {
    if (connect.signIn) {
      if (connect.signIn.step === 'device') {
        void flow.signIn(connect.signIn.provider, 'code');
        return;
      }
      if (connect.signIn.step === 'opening' || connect.signIn.step === 'browser') {
        flow.cancelSignIn();
        return;
      }
      if (connect.signIn.step === 'failed' && connect.signIn.cause === 'not-eligible') {
        apiMode = true;
        return;
      }
      void flow.signIn(connect.signIn.provider, 'browser');
      return;
    }
    if (showApiForm) {
      if (!apiValid) return;
      void flow.saveKey(apiProvider, apiKey.trim(), apiProvider === customProvider ? serverUrl.trim() : undefined);
      return;
    }
    if (chosenReady) {
      void flow.useAi(chosenReady.provider);
      return;
    }
    if (primary.kind === 'signin') {
      void flow.signIn(primary.provider, primary.how);
      return;
    }
    if (primary.kind === 'api-key') {
      apiMode = true;
    }
  }

  async function copyDeviceCode(code: string) {
    try {
      await navigator.clipboard.writeText(code);
      onToast?.(t.codeCopied);
    } catch {
      onToast?.(t.codeCopied);
    }
  }
</script>

<main class="stage-wrap is-centered">
  <div class="split-stage is-middle stage-enter">
    <section class="split-left" aria-label={t.connectTitle}>
      <div class={['emblem-box', emblemTone !== 'default' ? `is-${emblemTone}` : '']}>
        {#if connect.signIn?.step === 'failed' || connect.trying?.problem}
          <CircleAlert size={26} strokeWidth={1.7} aria-hidden="true" />
        {:else if connect.signIn?.step === 'opening' || connect.signIn?.step === 'browser' || (connect.trying && !connect.trying.problem)}
          <LoaderCircle size={26} strokeWidth={1.7} class="spin" aria-hidden="true" />
        {:else}
          <AnvilMark class="emblem-anvil" />
        {/if}
      </div>

      <h1 class="hero-title">{headline}</h1>
      {#if subtitle}<p class="sub-copy">{subtitle}</p>{/if}

      {#if connect.signIn?.step === 'failed' && connect.signIn.detail}
        <RawError detail={connect.signIn.detail} label={t.rawDetails} />
      {:else if connect.trying?.problem?.detail}
        <RawError detail={connect.trying.problem.detail} label={t.rawDetails} />
      {/if}

      <div class="action-bar">
        {#if primary.kind === 'looking'}
          <button type="button" class="btn btn-lg btn-primary" disabled>
            <LoaderCircle size={17} class="spin" aria-hidden="true" />
            {t.connectLooking}
          </button>
        {:else if primary.kind === 'browser-wait'}
          <button type="button" class="btn btn-lg btn-secondary" onclick={() => flow.cancelSignIn()}>
            {t.cancelSignIn}
          </button>
          {#if connect.signIn}
            <button type="button" class="btn btn-ghost" onclick={() => void flow.signIn(connect.signIn!.provider, 'code')}>
              {t.signInByCode}
            </button>
          {/if}
        {:else}
          <button type="button" class="btn btn-lg btn-primary" disabled={(showApiForm && (!apiValid || (connect.trying !== null && !connect.trying.problem)))} onclick={runPrimary}>
            {#if connect.signIn?.step === 'device'}<ExternalLink size={17} aria-hidden="true" />{/if}
            {leftCtaLabel}
          </button>

          {#if connect.signIn?.step === 'device'}
            <button type="button" class="btn btn-ghost" onclick={() => flow.cancelSignIn()}>{t.cancelSignIn}</button>
          {:else if connect.signIn?.step === 'failed' && connect.signIn.cause !== 'not-eligible'}
            <button type="button" class="btn btn-ghost" onclick={() => (apiMode = true)}>{t.connectWithApiKey}</button>
          {:else if showApiForm && !connect.trying}
            <button type="button" class="btn btn-ghost" onclick={() => (apiMode = false)}>{base.cancel}</button>
          {:else}
            <button type="button" class="btn btn-ghost" onclick={() => flow.later()}>{t.chooseLater}</button>
          {/if}
        {/if}
      </div>

      {#if !connect.signIn && !showApiForm && connect.found !== null}
        <div class="quiet-links">
          <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.findAi()}>
            <RefreshCw size={15} aria-hidden="true" />{t.findAgain}
          </button>
        </div>
      {/if}
    </section>

    <section class="split-right" aria-label={t.connectOtherWay}>
      {#if connect.signIn?.step === 'device'}
        {@const device = connect.signIn}
        <div class="code-plate">
          <div>
            <div class="eyebrow">{aiDisplayName(device.provider, t, providerName)}</div>
            <div class="code-value">{device.code}</div>
          </div>
          <button type="button" class="btn btn-secondary" onclick={() => void copyDeviceCode(device.code)}>
            <Copy size={16} aria-hidden="true" />{t.copyCode}
          </button>
        </div>
        <div class="plate plate-pad">
          <p class="fact-line mono">{device.url}</p>
        </div>
      {:else if connect.signIn?.step === 'opening' || connect.signIn?.step === 'browser'}
        <div class="plate plate-pad wait-plate">
          <div class="eyebrow"><LoaderCircle size={16} class="spin" aria-hidden="true" />{aiDisplayName(connect.signIn.provider, t, providerName)}</div>
          <p class="sub-copy">{t.connectBrowserSub}</p>
        </div>
      {:else if showApiForm}
        <form class="plate plate-pad api-form" onsubmit={(event) => { event.preventDefault(); runPrimary(); }}>
          <label class="field-label">
            <span>{base.provider}</span>
            <select class="select-input" bind:value={apiProvider} disabled={connect.trying !== null && !connect.trying.problem}>
              {#each publicProviders as [id, name] (id)}
                <option value={id}>{name}</option>
              {/each}
              <option value={customProvider}>{base.customServer}</option>
            </select>
          </label>

          {#if apiProvider === customProvider}
            <label class="field-label">
              <span>{base.serverUrl}</span>
              <input class="text-input mono" type="url" bind:value={serverUrl} placeholder={t.serverUrlPlaceholder} autocomplete="off" spellcheck="false" />
            </label>
          {/if}

          <label class="field-label">
            <span>{apiProvider === customProvider ? base.apiKeyOptional : base.apiKey}</span>
            <input class="text-input" type="password" bind:value={apiKey} placeholder={t.apiKeyPlaceholder} autocomplete="off" spellcheck="false" />
          </label>

          <p class="fact-line">
            <KeyRound size={14} aria-hidden="true" />
            <span>{t.aiKeyNote}</span>
          </p>
        </form>
      {:else if connect.found === null}
        <div class="plate plate-pad looking-plate" role="status">
          <LoaderCircle size={20} class="spin" aria-hidden="true" />
          <span>{t.connectLooking}</span>
        </div>
      {:else}
        <div class={['choice-stack', { 'is-dense': items.length > 3 }]}>
          {#each items as item (item.provider)}
            {@const isReady = item.state === 'ready'}
            {@const isSelected = isReady && chosenReady?.provider === item.provider}
            {@const name = aiDisplayName(item.provider, t, providerName)}
            {@const isCodexLike = item.provider === 'openai-codex' || item.provider === 'chatgpt'}
            <button
              type="button"
              class={['choice-card', { 'is-selected': isSelected, 'is-muted': !isReady }]}
              onclick={() => {
                if (isReady) selectedProvider = item.provider;
                else if (isCodexLike) void flow.signIn(item.provider, 'browser');
              }}
            >
              <div class="choice-main">
                {#if isReady}
                  <span class="choice-radio" aria-hidden="true"></span>
                {/if}
                <div class="choice-text">
                  <div class="choice-title-row">
                    <span class="choice-title">{name}</span>
                    {#if isReady}
                      <span class={['pill', item.kind === 'key' ? 'pill-warn' : 'pill-sage']}>
                        {#if item.kind !== 'key'}<Check size={12} strokeWidth={2.4} aria-hidden="true" />{/if}
                        {aiStateLabel(item.state, t)}
                      </span>
                    {:else}
                      <span class="pill">{aiStateLabel(item.state, t)}</span>
                    {/if}
                  </div>
                  <span class="choice-sub">
                    {aiBillingNote(item, t)}{item.account && !(item.provider === 'claude-code' && item.kind === 'key') ? ` · ${item.account}` : ''}
                  </span>
                </div>
              </div>
              <div class="choice-right">
                {#if !isReady && isCodexLike}
                  <span class="pill pill-cream">{fmt(t.signInWith, { name: 'ChatGPT' })}</span>
                {:else if isReady && item.kind === 'local'}
                  <span class="choice-time">{t.priceFree}</span>
                {/if}
              </div>
            </button>
          {/each}

          <div class="plate-list other-ways">
            <button type="button" class="kv-row" onclick={() => { apiProvider = 'openrouter'; apiMode = true; }}>
              <span class="kv-key row-icon"><KeyRound size={16} aria-hidden="true" />{t.connectWithApiKey}</span>
              <span class="kv-val">{t.aiKeyNote}</span>
            </button>
            <button type="button" class="kv-row" onclick={() => { apiProvider = customProvider; apiMode = true; }}>
              <span class="kv-key row-icon"><Server size={16} aria-hidden="true" />{t.connectCustomServer}</span>
              <span class="kv-val">{base.customServer}</span>
            </button>
          </div>
        </div>
      {/if}
    </section>
  </div>
</main>

<style>
  .emblem-box :global(.emblem-anvil) { width: 28px; height: 21px; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); max-width: 44ch; }
  .quiet-links { display: flex; flex-wrap: wrap; gap: 4px; margin-inline-start: -10px; }
  .choice-card.is-muted { border-color: var(--line-soft); }
  .choice-stack.is-dense { gap: 8px; }
  .choice-stack.is-dense .choice-card { min-height: 62px; padding: 12px 16px; }
  .code-plate {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 20px 22px;
    background: var(--bg-deep);
    border: 1px solid var(--line);
    border-radius: var(--radius-stage);
  }
  .code-value {
    margin-top: 6px;
    font-family: var(--font-mono);
    font-size: var(--fs-2xl);
    font-weight: 700;
    letter-spacing: 0.14em;
    color: var(--cream);
    user-select: all;
  }
  .wait-plate, .api-form { display: flex; flex-direction: column; gap: 14px; }
  .looking-plate { display: flex; align-items: center; gap: 12px; color: var(--fg-2); }
  .other-ways { margin-top: 2px; }
  .other-ways .kv-val { white-space: nowrap; }
  .row-icon { display: inline-flex; align-items: center; gap: 8px; color: var(--fg); font-weight: 560; }
  :global(.spin) { animation: moruSpin 1.1s linear infinite; }
  @keyframes moruSpin { to { transform: rotate(360deg); } }
</style>
