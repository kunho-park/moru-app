<script lang="ts">
  import { ChevronLeft, ChevronRight, CircleAlert, Clock, LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/svelte';
  import { flowCopy, fmt } from './flowCopy';
  import type { Locale, MapLook } from './ipc';
  import {
    inspectLookOverflow,
    lookDisplaySize,
    lookErrorText,
    lookKindLabel,
    lookPlaceMeta,
    overflowSummaryFor,
    valueRuntimeHint,
  } from './mapLooks';
  import type { LookState } from './mapLookShelf.svelte';
  import GameLookSvg from './GameLookSvg.svelte';
  import RawError from './RawError.svelte';
  import { reviewCopy } from './reviewCopy';

  let {
    entry = null,
    look = null,
    locale,
    maxHeight = 360,
    compact = false,
    deskBusy = false,
    activeRow = null,
    showOverflowBanner = true,
    onRetry,
  }: {
    entry?: LookState | null;
    look?: MapLook | null;
    locale: Locale;
    maxHeight?: number;
    compact?: boolean;
    deskBusy?: boolean;
    activeRow?: number | null;
    showOverflowBanner?: boolean;
    onRetry?: () => void;
  } = $props();

  let t = $derived(reviewCopy(locale));
  let f = $derived(flowCopy(locale));
  let num = $derived(new Intl.NumberFormat(locale));

  let data = $derived(look ?? entry?.data ?? null);
  let status = $derived(look ? 'ready' : (entry?.status ?? 'loading'));
  let refreshing = $derived(Boolean(entry?.refreshing && data));
  let errorDetail = $derived(entry?.error ?? null);

  let placeIndex = $state(0);
  let toggledOriginal = $state(false);
  let holdingOriginal = $state(false);
  let trayWidth = $state(0);
  let renderedZoom = $state(1);

  let places = $derived(data?.places ?? []);
  let safePlaceIndex = $derived(places.length > 0 ? Math.min(placeIndex, places.length - 1) : 0);
  let place = $derived(places[safePlaceIndex] ?? null);
  let hasTranslation = $derived(Boolean(place?.after));
  let showingOriginal = $derived(!hasTranslation || holdingOriginal || toggledOriginal);
  let activeLook = $derived(place ? (showingOriginal ? place.before : (place.after ?? place.before)) : null);

  let kindLabel = $derived(activeLook ? lookKindLabel(activeLook, locale) : '');
  let placeMeta = $derived(place ? lookPlaceMeta(place, locale) : '');
  let overflow = $derived(place ? inspectLookOverflow(place, showingOriginal) : null);
  let summary = $derived(place ? overflowSummaryFor(place, locale) : null);

  // Measure available tray width and lock zoom + tray box across before/after so toggling never shifts layout.
  let availWidth = $derived(trayWidth > 40 ? trayWidth - (compact ? 16 : 20) : (compact ? 300 : 480));
  let pairFrame = $derived.by(() => {
    if (!place) return null;
    const beforeSize = lookDisplaySize(place.before, availWidth, maxHeight);
    const afterSize = place.after ? lookDisplaySize(place.after, availWidth, maxHeight) : null;
    const zoom = afterSize ? Math.min(beforeSize.zoom, afterSize.zoom) : beforeSize.zoom;
    const viewW = Math.max(beforeSize.viewW, afterSize?.viewW ?? 0);
    const minHeight = Math.round(Math.max(beforeSize.viewH, afterSize?.viewH ?? 0) * zoom);
    const lockViewW = place.before.kind === 'sign' || place.before.kind === 'chat' ? viewW : null;
    return { zoom, lockViewW, minHeight };
  });

  function stopHold() {
    holdingOriginal = false;
  }

  function stepPlace(delta: number) {
    if (places.length <= 1) return;
    placeIndex = (safePlaceIndex + delta + places.length) % places.length;
  }
</script>

{#if status !== 'gone'}
  <div class={['look-stage', { 'is-compact': compact }]}>
    {#if place && activeLook}
      <div class="look-bar">
        <div class="look-bar-meta">
          <span class="look-kind">{kindLabel}</span>
          {#if placeMeta}
            <span class="look-meta mono truncate" title={placeMeta}>{placeMeta}</span>
          {/if}
          {#if renderedZoom >= 2 && Number.isInteger(renderedZoom)}
            <span class="look-zoom mono">{renderedZoom}×</span>
          {/if}
          {#if !hasTranslation}
            <span class="pill">{t.pictureUntranslated}</span>
          {/if}
          {#if overflow?.hasValues}
            <span class="pill look-val-pill" title={valueRuntimeHint(locale)}>{t.lookValueTag}</span>
          {/if}
          {#if refreshing}
            <span class="look-busy" role="status">
              <LoaderCircle size={12} class="spin" aria-hidden="true" />
            </span>
          {/if}
        </div>

        <div class="look-bar-controls">
          {#if places.length > 1 || (data && data.count > 1)}
            <div class="place-pager">
              {#if places.length > 1}
                <button
                  type="button"
                  class="pager-btn"
                  aria-label={t.lookPrevPlace}
                  onclick={() => stepPlace(-1)}
                >
                  <ChevronLeft size={14} />
                </button>
                <span class="pager-pos mono">{num.format(safePlaceIndex + 1)}/{num.format(places.length)}</span>
                <button
                  type="button"
                  class="pager-btn"
                  aria-label={t.lookNextPlace}
                  onclick={() => stepPlace(1)}
                >
                  <ChevronRight size={14} />
                </button>
              {/if}
              {#if data && data.count > places.length}
                <span class="pager-total">{fmt(t.lookPlacesTotal, { n: num.format(data.count) })}</span>
              {/if}
            </div>
          {/if}

          {#if hasTranslation}
            <div class="look-toggle" role="group" aria-label={t.lookHoldOriginal}>
              <button
                type="button"
                class={['look-toggle-btn', { 'is-active is-translated': !showingOriginal }]}
                aria-pressed={!showingOriginal}
                onclick={() => { toggledOriginal = false; holdingOriginal = false; }}
              >
                {t.pictureTranslated}
              </button>
              <button
                type="button"
                class={['look-toggle-btn', { 'is-active is-original': showingOriginal }]}
                aria-pressed={showingOriginal}
                onclick={() => { toggledOriginal = true; holdingOriginal = false; }}
              >
                {t.pictureOriginal}
              </button>
            </div>
          {/if}
        </div>
      </div>

      <!-- Fixed-slot canvas: press-and-hold peeks at original with zero layout shift -->
      <div class="look-tray" bind:clientWidth={trayWidth}>
        <button
          type="button"
          class={['look-canvas-btn', { 'is-holdable': hasTranslation }]}
          style:min-height={pairFrame ? `${pairFrame.minHeight}px` : undefined}
          title={hasTranslation ? t.lookHoldOriginal : undefined}
          aria-label={hasTranslation ? `${kindLabel} · ${t.lookHoldOriginal}` : kindLabel}
          disabled={!hasTranslation}
          onpointerdown={(event) => { if (hasTranslation && event.button === 0) holdingOriginal = true; }}
          onpointerup={stopHold}
          onpointerleave={stopHold}
          onpointercancel={stopHold}
          onclick={(event) => { if (event.detail === 0 && hasTranslation) toggledOriginal = !toggledOriginal; }}
        >
          <GameLookSvg
            look={activeLook}
            {locale}
            maxWidth={availWidth}
            {maxHeight}
            fixedZoom={pairFrame?.zoom ?? null}
            fixedViewW={pairFrame?.lockViewW ?? null}
            {activeRow}
            onScale={(z) => (renderedZoom = z)}
          />
        </button>
      </div>

      {#if showOverflowBanner && summary}
        <div
          class={['look-overflow-bar', summary.tone === 'danger' ? 'is-danger' : 'is-warn', { 'is-muted': showingOriginal }]}
          role="status"
        >
          <TriangleAlert size={14} aria-hidden="true" />
          <div class="look-overflow-text">
            <strong>{summary.label}</strong>
            {#if summary.refused && summary.refusedLabel && summary.label !== summary.refusedLabel}
              <span class="pill pill-danger">{summary.refusedLabel}</span>
            {/if}
            {#if summary.refusedReasons.length > 0}
              <span class="look-overflow-reason">{summary.refusedReasons.join(' · ')}</span>
            {/if}
          </div>
        </div>
      {/if}

    {:else if status === 'loading'}
      <div class="look-empty is-loading" role="status">
        <div class="look-skeleton" aria-hidden="true"></div>
        <span class="look-state-row">
          <LoaderCircle size={15} class="spin" aria-hidden="true" />
          <span>{t.lookLoading}</span>
        </span>
      </div>

    {:else if status === 'busy'}
      <div class="look-empty is-info" role="status">
        <Clock size={18} class="info-ic" aria-hidden="true" />
        <strong class="look-empty-title">{lookErrorText('busy:', locale)}</strong>
        {#if onRetry}
          <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
            <RefreshCw size={14} aria-hidden="true" />{t.retry}
          </button>
        {/if}
      </div>

    {:else}
      <div class="look-empty is-danger" role="alert">
        <CircleAlert size={18} class="danger-text" aria-hidden="true" />
        <strong class="look-empty-title">{lookErrorText(errorDetail ?? '', locale)}</strong>
        {#if errorDetail}
          <RawError detail={errorDetail} label={f.rawDetails} />
        {/if}
        {#if onRetry}
          <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
            <RefreshCw size={14} aria-hidden="true" />{t.retry}
          </button>
        {/if}
      </div>
    {/if}
  </div>
{/if}

<style>
  .look-stage {
    display: flex;
    flex-direction: column;
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
    border-radius: var(--radius-card);
    overflow: hidden;
    min-width: 0;
  }

  .look-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 6px 10px;
    padding: 6px 12px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface);
  }
  .is-compact .look-bar { padding: 5px 10px; }

  .look-bar-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 7px;
    min-width: 0;
  }
  .look-kind {
    font-size: var(--fs-xs);
    font-weight: 650;
    color: var(--fg);
  }
  .look-meta, .look-zoom {
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .look-val-pill {
    background: var(--info-soft);
    color: var(--info);
  }
  .look-busy {
    display: inline-flex;
    align-items: center;
    color: var(--fg-muted);
  }

  .look-bar-controls {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    flex: none;
  }

  .place-pager {
    display: inline-flex;
    align-items: center;
    gap: 2px;
    padding: 2px;
    border-radius: var(--radius-control);
    border: 1px solid var(--line-soft);
    background: var(--bg-deep);
  }
  .pager-btn {
    display: grid;
    place-items: center;
    width: 28px;
    height: 28px;
    border-radius: 4px;
    color: var(--fg-muted);
  }
  .pager-btn:hover { background: var(--surface-2); color: var(--fg); }
  .pager-pos {
    font-size: var(--fs-xs);
    color: var(--fg-2);
    padding: 0 4px;
    font-variant-numeric: tabular-nums;
  }
  .pager-total {
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    padding: 0 5px;
    white-space: nowrap;
  }

  .look-toggle {
    display: inline-flex;
    padding: 2px;
    border-radius: var(--radius-control);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
    gap: 2px;
    flex: none;
  }
  .look-toggle-btn {
    min-height: 32px;
    padding: 0 10px;
    border-radius: 4px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--fg-muted);
    white-space: nowrap;
  }
  .look-toggle-btn:hover { color: var(--fg); }
  .look-toggle-btn.is-active.is-translated {
    background: var(--sage-soft);
    color: var(--ok);
  }
  .look-toggle-btn.is-active.is-original {
    background: var(--cream-soft);
    color: var(--cream);
  }

  .look-tray {
    display: grid;
    place-items: center;
    padding: 12px 10px;
    min-width: 0;
    overflow: hidden;
  }
  .is-compact .look-tray { padding: 8px; }

  .look-canvas-btn {
    display: flex;
    align-items: flex-start;
    justify-content: center;
    max-width: 100%;
    padding: 0;
    border-radius: 4px;
    touch-action: manipulation;
  }
  .look-canvas-btn.is-holdable { cursor: pointer; }
  .look-canvas-btn:disabled { cursor: default; opacity: 1; }

  .look-overflow-bar {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 8px 12px;
    border-top: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
    line-height: var(--leading-ui);
    transition: opacity var(--dur-fast) var(--ease-out);
  }
  .look-overflow-bar.is-muted { opacity: 0.48; }
  .look-overflow-bar.is-danger {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .look-overflow-bar.is-warn {
    background: var(--warn-soft);
    color: var(--warn);
  }
  .look-overflow-bar :global(svg) { flex: none; margin-top: 2px; }
  .look-overflow-text {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 5px 8px;
    min-width: 0;
  }
  .look-overflow-reason { color: var(--fg-2); }

  .look-empty {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    text-align: center;
    gap: 8px;
    min-height: 112px;
    padding: 18px 16px;
  }
  .is-compact .look-empty { min-height: 88px; padding: 14px 12px; }
  .look-empty.is-danger { background: var(--danger-soft); }
  .look-empty.is-info { background: var(--info-soft); }
  .look-empty :global(.info-ic) { color: var(--info); }
  .look-empty :global(details) { max-width: 100%; text-align: start; }
  .look-empty-title { font-size: var(--fs-sm); font-weight: 620; color: var(--fg); }

  .look-state-row {
    position: relative;
    z-index: 1;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-xs);
    color: var(--fg-muted);
  }
  .look-skeleton {
    position: absolute;
    inset: 12px;
    border-radius: var(--radius-control);
    background: var(--line-soft);
    opacity: 0.55;
    animation: lookPulse 1.4s ease-in-out infinite;
  }
  @keyframes lookPulse {
    0%, 100% { opacity: 0.35; }
    50% { opacity: 0.65; }
  }
</style>
