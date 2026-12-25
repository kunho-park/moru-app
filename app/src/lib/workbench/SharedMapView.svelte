<script lang="ts">
  import { CircleAlert, Download, Globe, LoaderCircle, Map as MapIcon, Package } from '@lucide/svelte';
  import type { CheckView, Flow } from './flow';
  import { flowCopy, fmt, problemText } from './flowCopy';
  import type { Locale } from './ipc';
  import RawError from './RawError.svelte';

  // A map's translation on moru.gg: `part` is what to do with it, or what it is.
  let { flow, view, locale, part }: {
    flow: Flow; view: Extract<CheckView, { state: 'shared_map' }>; locale: Locale; part: 'action' | 'facts';
  } = $props();

  let t = $derived(flowCopy(locale));
  let num = $derived(new Intl.NumberFormat(locale));
  let shared = $derived(view.shared);
  let left = $derived(shared.of - shared.lines);
  let packWay = $derived(shared.way === 'pack');
  // Mostly there: a copy now is worth more than the rest.
  let mostly = $derived(shared.lines >= shared.of * 0.8);
</script>

{#snippet take(primary: boolean)}
  <button type="button" class={['btn', primary ? 'btn-lg btn-primary' : 'btn-secondary']} onclick={() => void flow.takeShared()}>
    <Download size={primary ? 18 : 16} aria-hidden="true" />{left ? t.sharedMapTakePart : packWay ? t.sharedMapTakePack : t.sharedMapTake}
  </button>
{/snippet}
{#snippet rest(primary: boolean)}
  <button type="button" class={['btn', primary ? 'btn-lg btn-primary' : 'btn-secondary']} onclick={() => void flow.translateRest()}>
    {fmt(t.sharedMapRest, { n: num.format(left) })}
  </button>
{/snippet}

{#if part === 'action'}
  <h1 class="hero-title">{shared.exact ? t.sharedMapTitle : t.sharedMapPartTitle}</h1>
  {#if view.problem}
    <div class="notice-box is-danger" role="alert">
      <CircleAlert size={18} class="danger-text" aria-hidden="true" />
      <div class="notice-box-body">
        <strong class="notice-box-title">{problemText(view.problem.code, t, view.problem.detail)}</strong>
        <RawError detail={view.problem.detail} label={t.rawDetails} />
      </div>
    </div>
  {/if}
  {#if view.taking}
    <p class="fact-line" role="status"><LoaderCircle size={15} class="spin" aria-hidden="true" />{packWay ? t.sharedMapTakingPack : t.sharedMapTaking}</p>
  {:else}
    <div class="action-bar">
      {#if !left}{@render take(true)}
      {:else if mostly}{@render take(true)}{@render rest(false)}
      {:else}{@render rest(true)}{@render take(false)}{/if}
      {#if !left}
        <button type="button" class="btn btn-ghost" onclick={() => flow.translateAnyway()}>{t.translateAnywayCta}</button>
      {/if}
    </div>
    {#if left}
      <div class="quiet-links">
        <button type="button" class="btn btn-sm btn-ghost" onclick={() => flow.translateAnyway()}>{t.translateAnywayCta}</button>
      </div>
    {/if}
  {/if}
{:else}
  <div class="plate plate-pad facts">
    <div class="fact-line">
      <span class="pill pill-sage"><Globe size={13} aria-hidden="true" />moru.gg</span>
      {#if shared.way === 'pack'}
        <span class="pill pill-sage"><Package size={12} aria-hidden="true" />{t.wayPackTitle}</span>
      {:else if shared.way === 'copy'}
        <span class="pill"><MapIcon size={12} aria-hidden="true" />{t.wayCopyTitle}</span>
      {/if}
      <span class="name-original">{[shared.name, shared.version, shared.author].filter(Boolean).join(' · ')}</span>
    </div>
    <div class="stat-grid">
      <div class="stat-cell">
        <span class="stat-label">{t.sharedMapFit}</span>
        <span class="stat-num is-ok">{num.format(shared.lines)} / {num.format(shared.of)}</span>
      </div>
      <div class="stat-cell">
        <span class="stat-label">{left ? t.sharedMapLeft : t.sharedMapDownloads}</span>
        <span class="stat-num">{num.format(left || shared.downloads)}</span>
      </div>
    </div>
  </div>
{/if}

<style>
  .facts { display: flex; flex-direction: column; gap: 14px; }
  .quiet-links { display: flex; flex-wrap: wrap; gap: 4px; margin-inline-start: -12px; margin-top: -6px; }
</style>
