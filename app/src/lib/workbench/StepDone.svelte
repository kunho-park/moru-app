<script lang="ts">
  import { Check, CircleAlert, Copy, ExternalLink, FileArchive, FolderOpen, Globe, Info, LoaderCircle, Play, RefreshCw, SearchCheck, TriangleAlert, Undo2 } from '@lucide/svelte';
  import type { Flow } from './flow';
  import { flowCopy, fmt, problemText } from './flowCopy';
  import { price, usd } from './flowFigures';
  import { donePrimaryAction, formatOfferPrice } from './flowView';
  import type { Locale } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { loaderLabel } from './launcherCopy';
  import PackAvatar from './PackAvatar.svelte';
  import RawError from './RawError.svelte';
  import { reviewCopy } from './reviewCopy';

  let {
    flow,
    locale,
    onOpenReview,
    onOpenExport,
    onToast,
  }: {
    flow: Flow;
    locale: Locale;
    onOpenReview: () => void;
    onOpenExport: () => void;
    onToast?: (msg: string) => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let rev = $derived(reviewCopy(locale));
  let done = $derived(flow.done);
  let num = $derived(new Intl.NumberFormat(locale));
  let action = $derived(done ? donePrimaryAction(done, locale, t) : null);
  let packNameDraft = $state('');

  let packMeta = $derived.by(() => {
    if (!done) return '';
    const p = done.job.pack;
    return [p.version, loaderLabel(p.loader, p.minecraft), p.minecraft ? `MC ${p.minecraft}` : null].filter(Boolean).join(' · ');
  });

  function reasonLabel(reason: string): string {
    if (Object.hasOwn(rev, reason)) return rev[reason as keyof typeof rev];
    return reason;
  }

  function runAction(kind: NonNullable<typeof action>['kind'] | NonNullable<typeof action>['secondaryKind']) {
    if (!kind || !done) return;
    if (kind === 'play-game' || kind === 'open-launcher') void flow.play();
    else if (kind === 'other-pack') flow.go('packs');
    else if (kind === 'open-map-folder') void flow.openFolder();
    else if (kind === 'save-zip') void flow.saveZip();
    else if (kind === 'apply-now') void flow.place(done.place.hold === 'game_unsure');
    else if (kind === 'retry-left') void flow.retryLeft();
    else if (kind === 'review-all') void flow.reviewAll();
  }

  async function copyShareUrl(url: string) {
    try { await navigator.clipboard.writeText(url); } catch { /* ignore clipboard denial */ }
    onToast?.(t.shareCopied);
  }

  function submitName(event: SubmitEvent) {
    event.preventDefault();
    const cleaned = packNameDraft.trim();
    if (!cleaned) return;
    void flow.name(cleaned);
    packNameDraft = '';
  }
</script>

{#if done && action}
  <main class="stage-wrap is-centered">
    <div class="split-stage stage-enter">
      <!-- Left column: pack identity, outcome headline, placement facts, single sage CTA, utility links -->
      <section class="split-left">
        <div class="pack-anchor">
          <PackAvatar name={done.job.pack.name} icon={done.job.pack.icon} map={done.job.pack.map} size="lg" />
          <div class="pack-anchor-text">
            <span class="pack-anchor-name name-original" title={done.job.pack.name}>{done.job.pack.name}</span>
            {#if packMeta}<span class="fact-line">{packMeta}</span>{/if}
          </div>
        </div>

        <div class={['emblem-box', `is-${action.emblemTone}`]}>
          {#if action.emblemTone === 'warn'}
            <TriangleAlert size={26} strokeWidth={1.7} aria-hidden="true" />
          {:else if action.emblemTone === 'info'}
            <Info size={26} strokeWidth={1.7} aria-hidden="true" />
          {:else}
            <Check size={26} strokeWidth={2.2} aria-hidden="true" />
          {/if}
        </div>

        <h1 class="hero-title">{action.headline}</h1>

        <!-- Placement / Map Copy facts -->
        {#if done.copy}
          <p class="sub-copy">{fmt(t.mapCopySaved, { dir: done.copy.directory })}</p>
        {:else if done.place.state === 'done' && done.applied}
          <p class="sub-copy">
            {done.applied.resourcePack
              ? fmt(t.placeAppliedFact, { pack: done.applied.resourcePack })
              : t.placeAppliedPlain}
          </p>
          {#if done.restart}
            <div class="notice-box is-warn">
              <RefreshCw size={18} class="warning-text" aria-hidden="true" />
              <div class="notice-box-body"><span class="notice-box-sub">{t.placeRestartNote}</span></div>
            </div>
          {/if}
          {#if done.applied.manualDatapack}
            <p class="fact-line">{t.placeManualDatapack}</p>
          {/if}
        {:else if done.place.state === 'waiting'}
          <p class="sub-copy">{done.place.hold === 'game_unsure' ? t.placeWaitUnsure : t.placeWaitGame}</p>
        {:else if done.place.state === 'failed' && done.place.problem}
          <div class="notice-box is-danger" role="alert">
            <CircleAlert size={18} class="danger-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{problemText(done.place.problem.code, t)}</strong>
              <RawError detail={done.place.problem.detail} label={t.rawDetails} />
            </div>
          </div>
        {/if}

        {#if done.retry.running}
          {@const doneN = done.retry.running.done}
          {@const totalN = done.retry.running.total}
          {@const pct = totalN ? Math.min(100, Math.round((doneN / totalN) * 100)) : 35}
          <div class="progress-stack" role="status">
            <div class="progress-track"><div class="progress-fill" style:width={`${pct}%`}></div></div>
            <p class="fact-line">
              <LoaderCircle size={15} class="spin" aria-hidden="true" />
              {fmt(t.retryingProgress, { done: num.format(doneN), total: totalN != null ? num.format(totalN) : '—' })}
            </p>
          </div>
        {:else if done.retry.fixed != null && done.retry.fixed > 0}
          <p class="fact-line ok-text">{fmt(t.retryingFixed, { n: num.format(done.retry.fixed) })}</p>
        {/if}

        {#if done.problem}
          <div class="notice-box is-danger" role="alert">
            <CircleAlert size={18} class="danger-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{problemText(done.problem.code, t)}</strong>
              <RawError detail={done.problem.detail} label={t.rawDetails} />
            </div>
          </div>
        {/if}

        <!-- Single sage primary CTA in left column -->
        <div class="action-bar">
          <button type="button" class="btn btn-lg btn-primary" onclick={() => runAction(action.kind)}>
            {#if action.kind === 'play-game'}<Play size={17} aria-hidden="true" />
            {:else if action.kind === 'open-map-folder'}<FolderOpen size={17} aria-hidden="true" />
            {:else if action.kind === 'review-all'}<SearchCheck size={17} aria-hidden="true" />
            {:else if action.kind === 'retry-left'}<RefreshCw size={17} aria-hidden="true" />{/if}
            {action.label}
          </button>

          {#if action.secondaryKind && action.secondaryLabel}
            <button type="button" class="btn btn-secondary" onclick={() => runAction(action.secondaryKind)}>
              {#if action.secondaryKind === 'save-zip'}<FileArchive size={16} aria-hidden="true" />{/if}
              {action.secondaryLabel}
            </button>
          {/if}
        </div>

        <div class="utility-links">
          <button type="button" class="btn btn-sm btn-ghost" onclick={onOpenReview}>
            <SearchCheck size={15} aria-hidden="true" />{t.ctaOpenReview}
          </button>
          <button type="button" class="btn btn-sm btn-ghost" onclick={onOpenExport}>
            <FileArchive size={15} aria-hidden="true" />{t.ctaManualExport}
          </button>
          {#if done.applied}
            <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.takeOut()}>
              <Undo2 size={15} aria-hidden="true" />{t.ctaTakeOut}
            </button>
          {/if}
          {#if !done.copy}
            <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.openFolder()}>
              <FolderOpen size={15} aria-hidden="true" />{t.ctaOpenFolder}
            </button>
          {/if}
        </div>
      </section>

      <!-- Right column: Quality Receipt, 2.0 full-review card, left-over lines, moru.gg share / inline rename -->
      <section class="split-right">
        {#if done.unreviewed}
          <div class="plate plate-pad v20-card">
            <div class="eyebrow"><SearchCheck size={16} aria-hidden="true" />moru 2.1</div>
            <h2 class="section-title">{t.v20ReviewCardTitle}</h2>
            <p class="sub-copy">{t.v20ReviewCardSub}</p>
            {#if done.reviewCost}
              {@const rc = formatOfferPrice(done.reviewCost, locale, t)}
              <p class="fact-line">
                <strong>{rc.primary}</strong>
                {#if done.reviewCost.capUsd != null}
                  <span class="fact-dot" aria-hidden="true"></span>
                  <span>{fmt(t.detailCapExact, { cap: usd(done.reviewCost.capUsd) })}</span>
                {/if}
              </p>
            {/if}
          </div>
        {:else if done.quality}
          <div class="stat-grid">
            <div class="stat-cell">
              <span class="stat-label">{t.statLines}</span>
              <span class="stat-num">{num.format(done.quality.lines)}</span>
            </div>
            <div class="stat-cell">
              <span class="stat-label">{t.statReviewed}</span>
              <span class="stat-num is-ok">{num.format(done.quality.reviewed)}</span>
            </div>
            <div class="stat-cell">
              <span class="stat-label">{t.statCorrected}</span>
              <span class="stat-num">{num.format(done.quality.corrected)}</span>
            </div>
            <div class="stat-cell">
              <span class="stat-label">{done.quality.left > 0 ? t.statLeft : t.statTerms}</span>
              <span class={['stat-num', done.quality.left > 0 ? 'is-warn' : '']}>
                {done.quality.left > 0
                  ? num.format(done.quality.left)
                  : done.quality.terms != null ? num.format(done.quality.terms) : '—'}
              </span>
            </div>
          </div>
        {/if}

        {#if done.left.length > 0}
          <div class="plate-list">
            {#each done.left as item (item.file + item.reason)}
              <div class="kv-row">
                <div class="left-item">
                  <strong title={item.file}>{laneName(item.file, locale)}</strong>
                  <span class="fact-line">{reasonLabel(item.reason)}</span>
                </div>
                <span class="pill pill-warn">{num.format(item.lines)}</span>
              </div>
            {/each}
          </div>
        {/if}

        <!-- moru.gg Share Plate & inline pack rename -->
        {#if done.share.state === 'done' && done.share.url}
          <div class="share-plate">
            <div class="share-url">
              <Globe size={18} aria-hidden="true" />
              <div class="share-text">
                <strong>{t.shareDoneTitle}</strong>
                <span class="share-url-text" title={done.share.url}>{done.share.url}</span>
              </div>
            </div>
            <div class="action-bar">
              <button type="button" class="btn btn-sm btn-secondary" onclick={() => void copyShareUrl(done.share.url!)}>
                <Copy size={14} aria-hidden="true" />{t.shareCopyLink}
              </button>
              <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.openSite()}>
                <ExternalLink size={14} aria-hidden="true" />{t.shareOpenSite}
              </button>
            </div>
          </div>
        {:else if done.share.state === 'waiting' && done.share.hold === 'name'}
          <form class="plate plate-pad rename-plate" onsubmit={submitName}>
            <div class="eyebrow"><Globe size={16} aria-hidden="true" />moru.gg</div>
            <strong class="rename-title">{t.shareUnnamedTitle}</strong>
            <div class="rename-row">
              <input class="text-input" bind:value={packNameDraft} placeholder={t.shareUnnamedPlaceholder} aria-label={t.shareUnnamedTitle} />
              <button type="submit" class="btn btn-secondary" disabled={!packNameDraft.trim()}>{t.shareWithName}</button>
            </div>
          </form>
        {:else if done.share.state === 'waiting'}
          <div class="share-plate">
            <div class="share-url">
              <Globe size={18} aria-hidden="true" />
              <span class="sub-copy">{t.shareWaitOffline}</span>
            </div>
            <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.share()}>{t.shareRetryNow}</button>
          </div>
        {:else if done.share.state === 'failed'}
          <div class="notice-box is-warn">
            <CircleAlert size={18} class="warning-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{t.shareFailedTitle}</strong>
              {#if done.share.problem}<span class="notice-box-sub">{problemText(done.share.problem.code, t, done.share.problem.detail)}</span>{/if}
              {#if done.share.problem}<RawError detail={done.share.problem.detail} label={t.rawDetails} />{/if}
              <div class="action-bar">
                <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.share()}>{t.shareRetryNow}</button>
              </div>
            </div>
          </div>
        {:else if done.takenFrom}
          <div class="share-plate">
            <div class="share-url">
              <Globe size={18} aria-hidden="true" />
              <div class="share-text">
                <strong>{t.takenTitle}</strong>
                <span class="share-url-text" title={done.takenFrom}>{done.takenFrom}</span>
              </div>
            </div>
            <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.openSite()}>
              <ExternalLink size={14} aria-hidden="true" />{t.shareOpenSite}
            </button>
          </div>
        {:else if done.share.state === 'off'}
          <div class="share-plate">
            <div class="share-url">
              <Globe size={18} aria-hidden="true" />
              <span class="fact-line">{t.shareOffTitle}</span>
            </div>
            <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.share()}>{t.shareNow}</button>
          </div>
        {/if}

        <p class="fact-line spent-foot">
          {#if done.payer.kind === 'free'}
            {t.spentFree}
          {:else if done.payer.kind === 'plan'}
            {t.spentPlan}
          {:else}
            {@const p = price(done.spentUsd, locale)}
            {fmt(t.spentFinal, { about: p.about, usd: p.usd })}
          {/if}
        </p>
      </section>
    </div>
  </main>
{/if}

<style>
  .pack-anchor { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .pack-anchor-text { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .pack-anchor-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); }
  .progress-stack { display: flex; flex-direction: column; gap: 8px; max-width: 420px; }
  .utility-links { display: flex; flex-wrap: wrap; gap: 2px; margin-inline-start: -8px; }
  .utility-links :global(.btn-ghost) { padding: 0 9px; gap: 6px; }
  .v20-card { display: flex; flex-direction: column; gap: 10px; }
  .left-item { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .left-item strong { font-size: var(--fs-sm); color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .share-plate {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 14px 16px;
    background: var(--surface);
    border: 1px solid var(--line-soft);
    border-radius: var(--radius-stage);
  }
  .share-url { display: flex; align-items: center; gap: 10px; min-width: 0; flex: 1 1 200px; }
  .share-url > :global(svg) { color: var(--fg-muted); flex: none; }
  .share-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .share-text strong { font-size: var(--fs-sm); color: var(--fg); }
  .share-url-text { font-family: var(--font-mono); font-size: var(--fs-xs); color: var(--fg-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .rename-plate { display: flex; flex-direction: column; gap: 10px; }
  .rename-title { font-size: var(--fs-base); color: var(--fg); }
  .rename-row { display: flex; flex-wrap: wrap; gap: 8px; }
  .rename-row .text-input { flex: 1 1 200px; }
  .spent-foot { justify-content: flex-end; }
</style>
