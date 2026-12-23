<script lang="ts">
  import { Check, CircleAlert, Copy, ExternalLink, KeyRound, LoaderCircle, RefreshCw, Server } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow } from './flow';
  import { aiDisplayName, flowCopy, fmt, problemText, signInCauseText } from './flowCopy';
  import { aiBillingNote, aiStateLabel, connectionAction, connectPrimaryAction, visibleConnections } from './flowView';
  import type { AiConnection, Locale } from './ipc';
  import { customProvider, providerName, publicProviders } from './providers';
  import RawError from './RawError.svelte';

  let { flow, locale, onToast }: { flow: Flow; locale: Locale; onToast?: (msg: string) => void } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let connect = $derived(flow.connect);
  let items = $derived(visibleConnections(connect.found));
  let formOpen = $state(false);
  let apiProvider = $state('openrouter');
  let apiKey = $state('');
  let serverUrl = $state('');
  let chosen = $state<string | null>(null);

  let form = $derived(formOpen || connect.trying?.how === 'key');
  let trying = $derived(connect.trying !== null && !connect.trying.problem);
  let refused = $derived(connect.trying?.problem ?? null);
  let failed = $derived(connect.signIn?.step === 'failed' ? connect.signIn : null);
  let waiting = $derived(connect.signIn?.step === 'opening' || connect.signIn?.step === 'browser');
  let ready = $derived(items.filter((item) => item.state === 'ready'));
  let primary = $derived(connectPrimaryAction(connect, t, form, chosen ?? connect.using, locale));
  let selected = $derived(primary.kind === 'use' ? primary.provider : null);

  let headline = $derived.by(() => {
    if (waiting) return t.connectBrowserTitle;
    if (connect.signIn?.step === 'device') return t.connectCodeTitle;
    if (connect.signIn?.step === 'cancelled') return t.connectCancelledTitle;
    if (failed) return failed.cause === 'not-eligible' ? t.connectPlanSmallTitle : t.connectFailedTitle;
    if (trying) return t.connectKeyTryingTitle;
    if (refused) {
      return connect.trying?.how === 'key' ? t.connectKeyRefusedTitle
        : fmt(t.connectPickFailedTitle, { name: aiDisplayName(connect.trying!.provider, t, providerName) });
    }
    return t.connectTitle;
  });

  let subtitle = $derived.by(() => {
    if (waiting) return t.connectBrowserSub;
    if (connect.signIn?.step === 'device') return t.connectCodeSub;
    if (failed) return signInCauseText(failed.cause, t, base);
    if (refused) return problemText(refused.code, t);
    if (trying) return null;
    if (connect.found === null) return t.connectLooking;
    return ready[0] ? ready[0].kind === 'key' ? aiBillingNote(ready[0], t) : null : t.connectNoneSub;
  });
  let detail = $derived(failed?.detail || refused?.detail || null);

  let emblemTone = $derived<'default' | 'sage' | 'warn' | 'info'>(
    failed || refused ? 'warn' : connect.signIn && connect.signIn.step !== 'cancelled' || trying ? 'info' : ready.length > 0 ? 'sage' : 'default'
  );
  let formReady = $derived(!trying && Boolean(apiProvider === customProvider ? serverUrl.trim() : apiKey.trim()));

  function openForm(provider = apiProvider) {
    flow.cancelSignIn();
    apiProvider = provider;
    formOpen = true;
  }
  function closeForm() {
    flow.cancelSignIn();
    formOpen = false;
  }

  function runPrimary() {
    switch (primary.kind) {
      case 'code': void flow.openPage('code'); break;
      case 'waiting': flow.cancelSignIn(); break;
      case 'save-key':
        if (formReady) void flow.saveKey(apiProvider, apiKey.trim(), apiProvider === customProvider ? serverUrl.trim() : undefined);
        break;
      case 'form': openForm(); break;
      case 'use': void flow.useAi(primary.provider); break;
      case 'signin': void flow.signIn(primary.provider); break;
    }
  }

  function pick(item: AiConnection) {
    switch (connectionAction(item)) {
      case 'use':
        flow.cancelSignIn();
        chosen = item.provider;
        break;
      case 'signin': void flow.signIn(item.provider); break;
      case 'install': void flow.openPage('claude'); break;
      case 'again': void flow.findAi(); break;
    }
  }
  function pickLabel(item: AiConnection): string | null {
    switch (connectionAction(item)) {
      case 'use': return item.kind === 'local' ? t.priceFree : null;
      case 'signin': return fmt(t.signInWith, { name: aiDisplayName(item.provider, t, providerName) });
      case 'install': return item.state === 'too_old' ? t.updateClaude : t.installClaude;
      case 'again': return t.findAgain;
    }
  }

  async function copyDeviceCode(code: string) {
    try {
      await navigator.clipboard.writeText(code);
      onToast?.(t.codeCopied);
    } catch { /* The code is there to read. */ }
  }
</script>

<main class="stage-wrap is-centered">
  <div class="split-stage is-middle stage-enter">
    <section class="split-left" aria-label={t.connectTitle}>
      <div class={['emblem-box', emblemTone !== 'default' ? `is-${emblemTone}` : '']}>
        {#if failed || refused}
          <CircleAlert size={26} strokeWidth={1.7} aria-hidden="true" />
        {:else if waiting || trying}
          <LoaderCircle size={26} strokeWidth={1.7} class="spin" aria-hidden="true" />
        {:else}
          <AnvilMark class="emblem-anvil" />
        {/if}
      </div>

      <h1 class="hero-title">{headline}</h1>
      {#if subtitle}<p class="sub-copy">{subtitle}</p>{/if}
      {#if detail}<RawError {detail} label={t.rawDetails} />{/if}

      <div class="action-bar">
        {#if primary.kind === 'looking'}
          <button type="button" class="btn btn-lg btn-primary" disabled>
            <LoaderCircle size={17} class="spin" aria-hidden="true" />
            {t.connectLooking}
          </button>
        {:else if primary.kind === 'waiting'}
          <button type="button" class="btn btn-lg btn-secondary" onclick={runPrimary}>{primary.label}</button>
          {#if connect.signIn?.provider === 'openai-codex'}
            <button type="button" class="btn btn-ghost" onclick={() => void flow.signIn('openai-codex', 'code')}>{t.signInByCode}</button>
          {/if}
        {:else}
          <button type="button" class="btn btn-lg btn-primary" disabled={form && !formReady} onclick={runPrimary}>
            {#if primary.kind === 'code'}<ExternalLink size={17} aria-hidden="true" />
            {:else if trying}<LoaderCircle size={17} class="spin" aria-hidden="true" />{/if}
            {primary.label}
          </button>
          {#if primary.kind === 'code'}
            <button type="button" class="btn btn-ghost" onclick={() => flow.cancelSignIn()}>{t.cancelSignIn}</button>
          {:else if form}
            <button type="button" class="btn btn-ghost" onclick={closeForm}>{base.cancel}</button>
          {:else}
            <button type="button" class="btn btn-ghost" onclick={() => flow.later()}>{t.chooseLater}</button>
          {/if}
        {/if}
      </div>

      {#if !connect.signIn && !form && connect.found !== null}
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
      {:else if connect.signIn && waiting}
        <div class="plate plate-pad wait-plate">
          <div class="eyebrow"><LoaderCircle size={16} class="spin" aria-hidden="true" />{aiDisplayName(connect.signIn.provider, t, providerName)}</div>
          <p class="sub-copy">{t.connectBrowserSub}</p>
        </div>
      {:else if form}
        <form class="plate plate-pad api-form" onsubmit={(event) => { event.preventDefault(); runPrimary(); }}>
          <label class="field-label">
            <span>{base.provider}</span>
            <select class="select-input" bind:value={apiProvider} disabled={trying}>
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
            {@const label = pickLabel(item)}
            <button
              type="button"
              class={['choice-card', { 'is-selected': selected === item.provider, 'is-muted': !isReady }]}
              aria-pressed={isReady ? selected === item.provider : undefined}
              onclick={() => pick(item)}
            >
              <div class="choice-main">
                {#if isReady}
                  <span class="choice-radio" aria-hidden="true"></span>
                {/if}
                <div class="choice-text">
                  <div class="choice-title-row">
                    <span class="choice-title">{aiDisplayName(item.provider, t, providerName)}</span>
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
              {#if label}
                <div class="choice-right">
                  <span class={isReady ? 'choice-time' : 'pill pill-cream'}>{label}</span>
                </div>
              {/if}
            </button>
          {/each}

          <div class="plate-list other-ways">
            <button type="button" class="kv-row" onclick={() => openForm('openrouter')}>
              <span class="kv-key row-icon"><KeyRound size={16} aria-hidden="true" />{t.connectWithApiKey}</span>
              <span class="kv-val">{t.aiKeyNote}</span>
            </button>
            <button type="button" class="kv-row" onclick={() => openForm(customProvider)}>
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
