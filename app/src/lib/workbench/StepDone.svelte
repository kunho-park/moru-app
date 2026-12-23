<script lang="ts">
  import { Check, CircleAlert, Copy, ExternalLink, FileArchive, FolderOpen, Globe, Info, LoaderCircle, Play, RefreshCw, SearchCheck, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow } from './flow';
  import { flowCopy, fmt, kindLabel, problemText } from './flowCopy';
  import { price, usd } from './flowFigures';
  import { donePrimaryAction, formatOfferPrice, planUseLine } from './flowView';
  import type { Locale } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { loaderLabel } from './launcherCopy';
  import PackAvatar from './PackAvatar.svelte';
  import RawError from './RawError.svelte';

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
  let base = $derived(baseCopy(locale));
  let done = $derived(flow.done);
  let num = $derived(new Intl.NumberFormat(locale));
  let action = $derived(done ? donePrimaryAction(done, locale, t) : null);
  let packNameDraft = $state('');

  let packMeta = $derived.by(() => {
    if (!done) return '';
    const p = done.job.pack;
    return [p.version, loaderLabel(p.loader, p.minecraft), p.minecraft ? `MC ${p.minecraft}` : null].filter(Boolean).join(' · ');
  });

  // Only show figures that have a real value — never a dash placeholder.
  let statCells = $derived.by(() => {
    const q = done?.quality;
    if (!q) return [];
    const items: { key: string; label: string; value: string; tone?: 'ok' | 'warn' }[] = [];
    if (q.lines > 0) items.push({ key: 'lines', label: t.statLines, value: num.format(q.lines) });
    if (q.reviewed > 0) items.push({ key: 'reviewed', label: t.statReviewed, value: num.format(q.reviewed), tone: 'ok' });
    if (q.corrected > 0) items.push({ key: 'corrected', label: t.statCorrected, value: num.format(q.corrected) });
    if (q.left > 0) items.push({ key: 'left', label: t.statLeft, value: num.format(q.left), tone: 'warn' });
    else if (q.terms != null && q.terms > 0) items.push({ key: 'terms', label: t.statTerms, value: num.format(q.terms) });
    return items;
  });

  let previewSamples = $derived(done?.samples?.slice(0, 3) ?? []);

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
      <!-- Left column: single pack tile with integrated status mark, headline, placement fact, primary CTA -->
      <section class="split-left">
        <div class="pack-anchor">
          <div class="avatar-status-wrap">
            <PackAvatar name={done.job.pack.name} icon={done.job.pack.icon} map={done.job.pack.map} size="lg" />
            <span class={['avatar-badge', `is-${action.emblemTone}`]} aria-hidden="true">
              {#if action.emblemTone === 'warn'}
                <TriangleAlert size={13} strokeWidth={2.2} />
              {:else if action.emblemTone === 'info'}
                <Info size={13} strokeWidth={2.2} />
              {:else}
                <Check size={13} strokeWidth={2.6} />
              {/if}
            </span>
          </div>
          <div class="pack-anchor-text">
            <span class="pack-anchor-name name-original" title={done.job.pack.name}>{done.job.pack.name}</span>
            {#if packMeta}<span class="fact-line">{packMeta}</span>{/if}
          </div>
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
        {:else if done.place.state === 'doing'}
          <p class="fact-line" role="status"><LoaderCircle size={15} class="spin" aria-hidden="true" />{t.workPlaceTitle}</p>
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

      <!-- Right column: non-empty quality receipt, real translated preview lines, moru.gg share -->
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
        {:else if statCells.length > 0}
          <div class={['stat-grid', statCells.length === 3 ? 'cols-3' : statCells.length === 1 ? 'cols-1' : '']}>
            {#each statCells as cell (cell.key)}
              <div class="stat-cell">
                <span class="stat-label">{cell.label}</span>
                <span class={['stat-num', cell.tone === 'ok' ? 'is-ok' : cell.tone === 'warn' ? 'is-warn' : '']}>{cell.value}</span>
              </div>
            {/each}
          </div>
        {/if}

        <!-- Real result lines from this job -->
        {#if !done.unreviewed && previewSamples.length > 0}
          <section class="plate result-preview" aria-label={t.donePreviewTitle}>
            <div class="preview-head">
              <span class="eyebrow-xs">{t.donePreviewTitle}</span>
            </div>
            <div class="preview-list">
              {#each previewSamples as item (item.file + item.key)}
                <div class="preview-row">
                  <div class="preview-meta">
                    <span class="pill">{kindLabel(item.kind, base)}</span>
                    <span class="truncate subtle" title={item.file}>{laneName(item.file, locale)}</span>
                  </div>
                  <div class="preview-src">{item.source}</div>
                  <div class="preview-dst">
                    <span class="preview-arrow" aria-hidden="true">→</span>
                    <span>{item.text}</span>
                  </div>
                </div>
              {/each}
            </div>
          </section>
        {/if}

        {#if done.left.length > 0}
          <div class="plate-list">
            {#each done.left as item (item.file + item.reason)}
              <div class="kv-row">
                <div class="left-item">
                  <strong title={item.file}>{laneName(item.file, locale)}</strong>
                  <span class="fact-line">{t[`reason_${item.kind}`]}</span>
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
        {:else if done.share.state === 'doing'}
          <div class="share-plate" role="status">
            <div class="share-url">
              <LoaderCircle size={16} class="spin" aria-hidden="true" />
              <span class="fact-line">{t.workShareTitle}</span>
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
        {:else if done.share.state === 'off' && !done.job.pack.zip?.missingMods}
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
            {planUseLine(done.planUse, t) || t.spentPlan}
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
  .pack-anchor { display: flex; align-items: center; gap: 16px; min-width: 0; }
  .avatar-status-wrap { position: relative; flex: none; }
  .avatar-badge {
    position: absolute;
    right: -5px;
    bottom: -5px;
    width: 24px;
    height: 24px;
    border-radius: var(--radius-full);
    border: 2px solid var(--bg);
    display: grid;
    place-items: center;
  }
  .avatar-badge.is-sage { background: var(--sage); color: var(--on-sage); }
  .avatar-badge.is-warn { background: var(--warn); color: var(--bg-deep); }
  .avatar-badge.is-info { background: var(--info); color: var(--bg-deep); }
  .pack-anchor-text { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .pack-anchor-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); }
  .progress-stack { display: flex; flex-direction: column; gap: 8px; max-width: 420px; }
  .utility-links { display: flex; flex-wrap: wrap; gap: 2px; margin-inline-start: -8px; }
  .utility-links :global(.btn-ghost) { padding: 0 9px; gap: 6px; }
  .v20-card { display: flex; flex-direction: column; gap: 10px; }
  .left-item { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .left-item strong { font-size: var(--fs-sm); color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .stat-grid.cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .stat-grid.cols-1 { grid-template-columns: minmax(0, 1fr); }

  .result-preview { overflow: hidden; display: flex; flex-direction: column; }
  .preview-head { padding: 10px 16px; border-bottom: 1px solid var(--line-soft); background: var(--bg-deep); }
  .eyebrow-xs { font-size: var(--fs-xs); font-weight: 650; color: var(--fg-muted); }
  .preview-list { display: flex; flex-direction: column; }
  .preview-row { padding: 11px 16px; display: flex; flex-direction: column; gap: 4px; border-top: 1px solid var(--line-soft); }
  .preview-row:first-child { border-top: none; }
  .preview-meta { display: flex; align-items: center; gap: 8px; font-size: var(--fs-xs); }
  .preview-src { font-family: var(--font-en); font-size: var(--fs-xs); color: var(--fg-muted); overflow-wrap: anywhere; }
  .preview-dst { display: flex; align-items: baseline; gap: 6px; font-size: var(--fs-sm); font-weight: 600; color: var(--fg); overflow-wrap: anywhere; }
  .preview-arrow { color: var(--ok); font-weight: 700; flex: none; }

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

  @media (max-height: 620px) {
    .preview-list .preview-row:nth-child(n+3) { display: none; }
  }
</style>
