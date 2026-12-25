<script lang="ts">
  import { CircleAlert, Clock, ImageOff, LoaderCircle, RefreshCw, TriangleAlert } from '@lucide/svelte';
  import { flowCopy } from './flowCopy';
  import type { Locale, MapPicture } from './ipc';
  import { pictureErrorText, pictureLeftReason, pixelDisplaySize } from './mapPictures';
  import type { PictureState } from './mapPictureShelf.svelte';
  import RawError from './RawError.svelte';
  import { reviewCopy } from './reviewCopy';

  let {
    entry = null,
    picture = null,
    locale,
    label = '',
    heading = '',
    badge = '',
    maxHeight = 420,
    compact = false,
    embedded = false,
    deskBusy = false,
    showLeftSummary = true,
    onRetry,
  }: {
    entry?: PictureState | null;
    picture?: MapPicture | null;
    locale: Locale;
    label?: string;
    heading?: string;
    badge?: string;
    maxHeight?: number;
    compact?: boolean;
    embedded?: boolean;
    deskBusy?: boolean;
    showLeftSummary?: boolean;
    onRetry?: () => void;
  } = $props();

  let t = $derived(reviewCopy(locale));
  let f = $derived(flowCopy(locale));
  let num = $derived(new Intl.NumberFormat(locale));

  let data = $derived(picture ?? entry?.data ?? null);
  let status = $derived<PictureState['status']>(picture ? 'ready' : (entry?.status ?? 'loading'));
  let refreshing = $derived(Boolean(entry?.refreshing || (deskBusy && data !== null)));
  let error = $derived(picture ? null : (entry?.error ?? null));

  let toggledOriginal = $state(false);
  let holdingOriginal = $state(false);
  let trayWidth = $state(0);

  let hasTranslation = $derived(Boolean(data?.after));
  let showingOriginal = $derived(!hasTranslation || toggledOriginal || holdingOriginal);

  $effect(() => {
    if (!hasTranslation) {
      toggledOriginal = false;
      holdingOriginal = false;
    }
  });

  function measure(node: HTMLElement) {
    const update = () => { trayWidth = node.clientWidth; };
    update();
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(update);
    observer.observe(node);
    return () => observer.disconnect();
  }

  let coarse = $derived(data?.coarse !== false);

  let display = $derived.by(() => {
    if (!data) return null;
    const pad = embedded ? 28 : 16;
    const availW = trayWidth > 40 ? trayWidth - pad : (compact ? 320 : 520);
    return pixelDisplaySize(data.width, data.height, availW, maxHeight, compact ? 3 : 4, coarse);
  });

  let leftSummary = $derived.by(() => {
    if (!data?.left.length) return [];
    const seen = new Set<string>();
    for (const [, reason] of data.left) seen.add(pictureLeftReason(reason, locale));
    return [...seen];
  });

  function startHold(event: PointerEvent) {
    if (!hasTranslation || event.button !== 0) return;
    holdingOriginal = true;
    try { (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId); } catch { /* synthetic events */ }
  }

  function endHold(event: PointerEvent) {
    if (!holdingOriginal) return;
    holdingOriginal = false;
    try {
      const target = event.currentTarget as HTMLElement;
      if (target.hasPointerCapture(event.pointerId)) target.releasePointerCapture(event.pointerId);
    } catch { /* ignored */ }
  }
</script>

<div class={['pic-stage', { 'is-compact': compact, 'is-embedded': embedded }]}>
  {#if data && status !== 'gone'}
    <div class="pic-bar">
      <div class="pic-bar-meta">
        {#if heading}
          <span class="pic-heading">{heading}</span>
        {/if}
        {#if badge}
          <span class="pill">{badge}</span>
        {/if}
        {#if !hasTranslation}
          <span class="pill">{t.pictureUntranslated}</span>
        {/if}

        {#if !heading}
          <span class="pic-dims mono">
            {num.format(data.width)} × {num.format(data.height)}
            {#if coarse && display && display.zoom >= 2 && Number.isInteger(display.zoom)}
              · {display.zoom}×
            {/if}
          </span>
        {/if}

        {#if refreshing}
          <span class="pic-busy" role="status">
            <LoaderCircle size={13} class="spin" aria-hidden="true" />
            <span>{t.pictureRedrawing}</span>
          </span>
        {/if}
      </div>

      {#if hasTranslation}
        <div class="pic-toggle" role="group" aria-label={t.pictureHoldOriginal}>
          <button
            type="button"
            class={['pic-toggle-btn', { 'is-active is-translated': !showingOriginal }]}
            aria-pressed={!showingOriginal}
            onclick={() => { toggledOriginal = false; holdingOriginal = false; }}
          >
            {t.pictureTranslated}
          </button>
          <button
            type="button"
            class={['pic-toggle-btn', { 'is-active is-original': showingOriginal }]}
            aria-pressed={showingOriginal}
            onclick={() => { toggledOriginal = true; holdingOriginal = false; }}
          >
            {t.pictureOriginal}
          </button>
        </div>
      {/if}
    </div>

    <div class="pic-tray" {@attach measure}>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class={['pic-canvas', { 'is-interactive': hasTranslation, 'is-refreshing': refreshing, 'is-smooth': !coarse }]}
        style:width={display ? `${display.width}px` : `${data.width}px`}
        style:height={display ? `${display.height}px` : `${data.height}px`}
        title={hasTranslation ? t.pictureHoldOriginal : undefined}
        onpointerdown={startHold}
        onpointerup={endHold}
        onpointercancel={endHold}
      >
        <img
          src={data.before}
          alt={label ? `${label} · ${t.pictureOriginal}` : t.pictureOriginal}
          class={['pic-img', { 'is-hidden': hasTranslation && !showingOriginal }]}
          draggable="false"
        />
        {#if data.after}
          <img
            src={data.after}
            alt={label ? `${label} · ${t.pictureTranslated}` : t.pictureTranslated}
            class={['pic-img', { 'is-hidden': showingOriginal }]}
            draggable="false"
          />
        {/if}
      </div>
    </div>

    {#if status === 'busy' && error}
      <div class="pic-strip is-info" role="status">
        <Clock size={15} class="info-ic" aria-hidden="true" />
        <span class="pic-strip-text">{pictureErrorText(error, locale)}</span>
        {#if onRetry}
          <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
            <RefreshCw size={13} aria-hidden="true" />{t.retry}
          </button>
        {/if}
      </div>
    {:else if status === 'error' && error}
      <div class="pic-strip is-danger" role="alert">
        <CircleAlert size={15} class="danger-text" aria-hidden="true" />
        <div class="pic-strip-body">
          <span class="pic-strip-text">{pictureErrorText(error, locale)}</span>
          <RawError detail={error} label={f.rawDetails} />
        </div>
        {#if onRetry}
          <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
            <RefreshCw size={13} aria-hidden="true" />{t.retry}
          </button>
        {/if}
      </div>
    {/if}

    {#if showLeftSummary && leftSummary.length > 0}
      <div class="pic-strip is-warn" role="status">
        <TriangleAlert size={15} class="warning-text" aria-hidden="true" />
        <div class="pic-strip-body">
          <strong>{t.pictureNotDrawn}</strong>
          {#each leftSummary as reason (reason)}
            <span class="pic-strip-text">{reason}</span>
          {/each}
        </div>
      </div>
    {/if}

  {:else if status === 'loading'}
    <div class="pic-empty is-loading" style:min-height={compact ? '156px' : '220px'} role="status">
      <div class="pic-skeleton" aria-hidden="true"></div>
      <span class="pic-state-row">
        <LoaderCircle size={16} class="spin" aria-hidden="true" />
        <span>{t.pictureLoading}</span>
      </span>
    </div>

  {:else if status === 'gone'}
    <div class="pic-empty is-warn" style:min-height={compact ? '140px' : '180px'} role="status">
      <ImageOff size={22} class="warning-text" aria-hidden="true" />
      <strong class="pic-empty-title">{pictureErrorText(error ?? 'picture-gone:', locale)}</strong>
      {#if error}<RawError detail={error} label={f.rawDetails} />{/if}
    </div>

  {:else if status === 'busy'}
    <div class="pic-empty is-info" style:min-height={compact ? '140px' : '180px'} role="status">
      <Clock size={20} class="info-ic" aria-hidden="true" />
      <strong class="pic-empty-title">{pictureErrorText(error ?? 'busy:', locale)}</strong>
      {#if onRetry}
        <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
          <RefreshCw size={14} aria-hidden="true" />{t.retry}
        </button>
      {/if}
    </div>

  {:else}
    <div class="pic-empty is-danger" style:min-height={compact ? '140px' : '180px'} role="alert">
      <CircleAlert size={20} class="danger-text" aria-hidden="true" />
      <strong class="pic-empty-title">{pictureErrorText(error ?? '', locale)}</strong>
      {#if error}<RawError detail={error} label={f.rawDetails} />{/if}
      {#if onRetry}
        <button type="button" class="btn btn-sm btn-secondary" disabled={deskBusy} onclick={onRetry}>
          <RefreshCw size={14} aria-hidden="true" />{t.retry}
        </button>
      {/if}
    </div>
  {/if}
</div>

<style>
  .pic-stage {
    display: flex;
    flex-direction: column;
    border-radius: var(--radius-card);
    border: 1px solid var(--line-soft);
    background: var(--bg-deep);
    overflow: hidden;
    min-width: 0;
  }
  .pic-stage.is-embedded {
    border: none;
    border-radius: 0;
  }

  .pic-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px 12px;
    padding: 8px 12px;
    border-bottom: 1px solid var(--line-soft);
    background: var(--surface);
  }
  .is-compact .pic-bar { padding: 6px 12px; }
  .is-embedded .pic-bar { background: var(--bg-deep); padding: 8px 16px; }

  .pic-bar-meta {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .pic-heading {
    font-size: var(--fs-xs);
    font-weight: 650;
    color: var(--fg-muted);
  }
  .pic-dims {
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .pic-busy {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: var(--fs-xs);
    color: var(--fg-2);
  }

  .pic-toggle {
    display: inline-flex;
    background: var(--bg-deep);
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    padding: 2px;
    gap: 2px;
    flex: none;
  }
  .is-embedded .pic-toggle { background: var(--surface); }
  .pic-toggle-btn {
    min-height: 34px;
    padding: 0 11px;
    border-radius: 4px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--fg-muted);
    white-space: nowrap;
  }
  .pic-toggle-btn:hover { color: var(--fg); }
  .pic-toggle-btn.is-active.is-translated {
    background: var(--sage-soft);
    color: var(--ok);
  }
  .pic-toggle-btn.is-active.is-original {
    background: var(--cream-soft);
    color: var(--cream);
  }

  .pic-tray {
    display: grid;
    place-items: center;
    padding: 8px;
    min-width: 0;
    overflow: hidden;
  }
  .is-compact .pic-tray { padding: 10px 8px; }
  .is-embedded .pic-tray { padding: 12px 14px; background: var(--bg-deep); }

  /* Subtle token-only checkerboard so transparent regions stay legible in dark and light themes. */
  .pic-canvas {
    position: relative;
    flex: none;
    max-width: 100%;
    border: 1px solid var(--line);
    background:
      conic-gradient(var(--surface) 90deg, var(--bg-deep) 90deg 180deg, var(--surface) 180deg 270deg, var(--bg-deep) 270deg)
      0 0 / 16px 16px;
    user-select: none;
    touch-action: manipulation;
  }
  .pic-canvas.is-interactive { cursor: pointer; }
  .pic-canvas.is-refreshing .pic-img { opacity: 0.72; transition: opacity 140ms ease; }

  .pic-img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
    image-rendering: pixelated;
    user-select: none;
    -webkit-user-drag: none;
  }
  .pic-canvas.is-smooth .pic-img {
    image-rendering: auto;
  }
  .pic-img.is-hidden {
    visibility: hidden;
    pointer-events: none;
  }

  .pic-strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 10px;
    padding: 9px 12px;
    border-top: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
  }
  .pic-strip.is-warn { background: var(--warn-soft); color: var(--fg); }
  .pic-strip.is-danger { background: var(--danger-soft); color: var(--fg); }
  .pic-strip.is-info { background: var(--info-soft); color: var(--fg); }
  .pic-strip > :global(svg) { flex: none; }
  .pic-strip :global(.info-ic) { color: var(--info); }
  .pic-strip-body { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
  .pic-strip-body strong { font-size: var(--fs-xs); font-weight: 650; color: var(--fg); }
  .pic-strip-text { color: var(--fg-2); overflow-wrap: anywhere; }

  .pic-empty {
    position: relative;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 20px 16px;
    text-align: center;
  }
  .pic-empty.is-warn { background: var(--warn-soft); }
  .pic-empty.is-danger { background: var(--danger-soft); }
  .pic-empty.is-info { background: var(--info-soft); }
  .pic-empty :global(.info-ic) { color: var(--info); }
  .pic-empty :global(details) { max-width: 100%; text-align: start; }
  .pic-empty-title { font-size: var(--fs-sm); font-weight: 620; color: var(--fg); }

  .pic-state-row {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: 8px;
    font-size: var(--fs-sm);
    color: var(--fg-2);
  }
  .pic-skeleton {
    position: absolute;
    inset: 14px;
    border-radius: var(--radius-control);
    background: var(--line-soft);
    opacity: 0.55;
    animation: picPulse 1.4s ease-in-out infinite;
  }
  @keyframes picPulse {
    0%, 100% { opacity: 0.35; }
    50% { opacity: 0.65; }
  }
</style>
