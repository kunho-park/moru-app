<script lang="ts">
  import { Cable, Check, CircleAlert, Copy, ExternalLink, FileArchive, FolderOpen, Globe, Info, LoaderCircle, Map as MapIcon, Package, Play, RefreshCw, SearchCheck, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { Cost, DoneView, Flow, Problem } from './flow';
  import { flowCopy, fmt, kindLabel, problemText } from './flowCopy';
  import { price } from './flowFigures';
  import { donePrimaryAction, planUseLine, priceNote } from './flowView';
  import type { Locale } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { loaderLabel } from './launcherCopy';
  import { mapStayItems, mapStayKinds, mapStayTail } from './mapCopy';
  import PackAvatar from './PackAvatar.svelte';
  import PictureLook from './PictureLook.svelte';
  import ProgressBar from './ProgressBar.svelte';
  import RawError from './RawError.svelte';

  let {
    flow,
    locale,
    onOpenReview,
    onOpenExport,
    onOpenAiSettings,
    onToast,
  }: {
    flow: Flow;
    locale: Locale;
    onOpenReview: () => void;
    onOpenExport: () => void;
    onOpenAiSettings?: () => void;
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

  let donePictures = $derived(done?.pictures ?? 0);

  // Only show figures that have a real value — never a dash placeholder.
  let statCells = $derived.by(() => {
    const q = done?.quality;
    const items: { key: string; label: string; value: string; tone?: 'ok' | 'warn' }[] = [];
    if (q) {
      if (q.lines > 0) items.push({ key: 'lines', label: t.statLines, value: num.format(q.lines) });
      if (donePictures > 0) items.push({ key: 'pictures', label: t.statPictures, value: num.format(donePictures) });
      if (q.reviewed > 0) items.push({ key: 'reviewed', label: t.statReviewed, value: num.format(q.reviewed), tone: 'ok' });
      if (q.corrected > 0) items.push({ key: 'corrected', label: t.statCorrected, value: num.format(q.corrected) });
      if (q.left > 0) items.push({ key: 'left', label: t.statLeft, value: num.format(q.left), tone: 'warn' });
      else if (!donePictures && q.terms != null && q.terms > 0) items.push({ key: 'terms', label: t.statTerms, value: num.format(q.terms) });
    } else if (donePictures > 0) {
      items.push({ key: 'pictures', label: t.statPictures, value: num.format(donePictures) });
    }
    return items;
  });

  let busy = $derived(done?.place.state === 'doing' || done?.share.state === 'doing');
  let shown = $derived<(string | null | undefined)[]>([action?.kind, action?.secondaryKind]);
  let priorityShare = $derived(
    done ? (done.share.state === 'waiting' && done.share.hold === 'name') || done.share.state === 'failed' : false
  );
  let hasExtraRightCard = $derived(
    Boolean(done && (priorityShare || (done.review && !shown.includes('review')) || done.expandMap || (done.picturesUnread && done.picturesUnread.count > 0) || done.left.length > 0 || done.picture))
  );
  let donePackWay = $derived(Boolean(done && done.job.pack.map && (done.copy?.way === 'pack' || done.job.way === 'pack')));
  let expandTitle = $derived.by(() => {
    if (!done?.expandMap) return '';
    const kinds = mapStayKinds(done.expandMap.stays, locale);
    return kinds ? fmt(t.expandMapTitleKinds, { kinds }) : t.expandMapTitlePlain;
  });
  let expandStayItems = $derived(done?.expandMap ? mapStayItems(done.expandMap.stays, locale) : []);
  let expandStayTail = $derived(mapStayTail(expandStayItems, locale, 4));
  let previewSamples = $derived(done?.samples?.slice(0, hasExtraRightCard ? 2 : 3) ?? []);
  let utilityCount = $derived(done ? 2 + (done.applied ? 1 : 0) + (!shown.includes('open-map-folder') ? 1 : 0) : 0);

  async function runAction(kind: NonNullable<typeof action>['kind'] | null) {
    if (!kind || !done) return;
    if (kind === 'play-game' || kind === 'open-launcher') void flow.play();
    else if (kind === 'other-pack') flow.go('packs');
    else if (kind === 'open-map-folder') void flow.openFolder();
    else if (kind === 'save-zip') { if (await flow.saveZip()) onToast?.(t.zipSaved); }
    else if (kind === 'save-pack') { if (await flow.savePack?.()) onToast?.(t.packSaved); }
    else if (kind === 'apply-now') void flow.place(done.place.hold === 'game_unsure');
    else if (kind === 'find-folder') void flow.findFolder();
    else if (kind === 'send-fixes') void flow.sendFixes();
    else if (kind === 'retry-left') void flow.retryLeft();
    else if (kind === 'review') void flow.reviewAll();
  }
  /** What asks an AI waits until its price shows; without one, pressing works it out again. */
  function waits(kind: NonNullable<typeof action>['kind'] | null): boolean {
    if (!done) return true;
    // One thing at a time with the job; the game, its folder and other packs are there all along.
    if (busy && kind && !['play-game', 'open-launcher', 'open-map-folder', 'other-pack'].includes(kind)) return true;
    const asked = kind === 'retry-left' ? done.retry : kind === 'review' ? done.review : null;
    return asked !== null && !asked.cost && !asked.problem;
  }
  function hold(share: DoneView['share']): string { return share.hold === 'network' ? t.shareWaitOffline : t.shareWaitSite; }

  async function copyShareUrl(url: string) {
    try {
      await navigator.clipboard.writeText(url);
      onToast?.(t.shareCopied);
    } catch { /* The address is there to read. */ }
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
            <div class="pack-anchor-title-row">
              <span class="pack-anchor-name name-original" title={done.job.pack.name}>{done.job.pack.name}</span>
              {#if done.job.pack.map && done.job.way}
                <span class={['pill', done.job.way === 'pack' ? 'pill-sage' : '']}>
                  {#if done.job.way === 'pack'}<Package size={12} aria-hidden="true" />{t.wayPackTitle}
                  {:else}<MapIcon size={12} aria-hidden="true" />{t.wayCopyTitle}{/if}
                </span>
              {/if}
            </div>
            {#if packMeta}<span class="fact-line">{packMeta}</span>{/if}
          </div>
        </div>

        <h1 class="hero-title">{action.headline}</h1>

        <!-- Placement / Map Copy facts -->
        {#if done.behind.place || done.behind.share}
          <ul class="behind-list">
            {#if done.behind.place}<li><TriangleAlert size={15} class="warning-text" aria-hidden="true" />{done.copy ? t.behindCopy : t.behindGame}</li>{/if}
            {#if done.behind.share}<li><TriangleAlert size={15} class="warning-text" aria-hidden="true" />{t.behindSite}</li>{/if}
          </ul>
        {/if}
        {#if done.copy}
          <p class="sub-copy">{fmt(donePackWay ? t.mapPackSaved : t.mapCopySaved, { dir: done.copy.directory })}</p>
        {:else if done.files.length > 0}
          <ul class="behind-list">
            {#each done.files as file (file.name)}
              <li class="saved-file">
                <FileArchive size={15} aria-hidden="true" />
                <span class="name-original">{file.name}</span>
                <span class="saved-to">→ {file.to === 'pack' ? t.packFolder : 'resourcepacks/'}</span>
              </li>
            {/each}
          </ul>
        {:else if done.place.state === 'done' && done.applied}
          <p class="sub-copy">
            {done.applied.resourcePack
              ? fmt(t.placeAppliedFact, { pack: done.applied.resourcePack })
              : t.placeAppliedPlain}
          </p>
          {#if done.applied.manualDatapack}
            <p class="fact-line">{t.placeManualDatapack}</p>
          {/if}
        {:else if done.place.state === 'doing'}
          <p class="fact-line" role="status">
            <LoaderCircle size={15} class="spin" aria-hidden="true" />{done.job.pack.map ? t.stage_place_map : t.workPlaceTitle}
          </p>
        {:else if done.place.state === 'waiting' && done.place.hold === 'folder'}
          <p class="fact-line mono">{done.job.pack.path}</p>
        {:else if done.place.state === 'waiting'}
          <p class="sub-copy">{done.place.hold === 'game_unsure' ? t.placeWaitUnsure : t.placeWaitGame}</p>
        {:else if done.place.state === 'failed' && done.place.problem}
          {@render problem(done.place.problem)}
        {/if}

        {#if done.retry.running}
          {@const { done: tried, total } = done.retry.running}
          <div class="progress-stack" role="status">
            <ProgressBar value={total ? tried / total : null} label={t.ctaOpenReview} />
            <p class="fact-line">
              {total == null ? t.startStarting : fmt(t.retryingProgress, { done: num.format(tried), total: num.format(total) })}
            </p>
          </div>
        {:else if done.retry.fixed}
          <p class="fact-line ok-text">{fmt(t.retryingFixed, { n: num.format(done.retry.fixed) })}</p>
        {/if}

        {#if done.problem}{@render problem(done.problem)}{/if}

        <!-- Single sage primary CTA in left column -->
        <div class="action-bar">
          <button type="button" class="btn btn-lg btn-primary" disabled={waits(action.kind)} onclick={() => void runAction(action.kind)}>
            {#if action.kind === 'play-game'}<Play size={17} aria-hidden="true" />
            {:else if action.kind === 'open-map-folder'}<FolderOpen size={17} aria-hidden="true" />
            {:else if action.kind === 'save-pack'}<Package size={17} aria-hidden="true" />
            {:else if action.kind === 'review'}<SearchCheck size={17} aria-hidden="true" />
            {:else if action.kind === 'retry-left'}<RefreshCw size={17} aria-hidden="true" />{/if}
            {action.label}
          </button>

          {#if action.secondaryKind && action.secondaryLabel}
            <button type="button" class="btn btn-secondary" disabled={waits(action.secondaryKind)} onclick={() => void runAction(action.secondaryKind)}>
              {#if action.secondaryKind === 'save-zip'}<FileArchive size={16} aria-hidden="true" />
              {:else if action.secondaryKind === 'open-map-folder'}<FolderOpen size={16} aria-hidden="true" />{/if}
              {action.secondaryLabel}
            </button>
          {/if}

          {#if done.packOnly && !shown.includes('save-pack')}
            <button type="button" class="btn btn-secondary" disabled={waits('save-pack')} onclick={() => void runAction('save-pack')}>
              <Package size={16} aria-hidden="true" />{t.ctaSavePack}
            </button>
          {/if}
        </div>

        {#if done.packOnly}
          <div class="pack-only-facts">
            {#if done.packOnly.full}
              <span class="pill pill-sage">{t.recommendedTag}</span>
            {/if}
            <span class="fact-line">
              {fmt(t.packOnlyCoverage, { covered: num.format(done.packOnly.covered), total: num.format(done.packOnly.total) })}
              <span class="fact-dot" aria-hidden="true"></span>
              {t.packOnlyLabel}
            </span>
          </div>
        {/if}

        {#if shown.includes('retry-left')}{@render cost(done.retry)}{/if}
        {#if shown.includes('review') && done.review}{@render cost(done.review)}{/if}

        <div class={['utility-links', { 'is-quad': utilityCount === 4 }]}>
          <button type="button" class="btn btn-sm btn-ghost" onclick={onOpenReview}>
            <SearchCheck size={14} aria-hidden="true" />{t.ctaOpenReview}
          </button>
          <button type="button" class="btn btn-sm btn-ghost" onclick={onOpenExport}>
            <FileArchive size={14} aria-hidden="true" />{t.ctaManualExport}
          </button>
          {#if done.applied}
            <button type="button" class="btn btn-sm btn-ghost" disabled={busy} onclick={() => void flow.takeOut()}>
              <Undo2 size={14} aria-hidden="true" />{t.ctaTakeOut}
            </button>
          {/if}
          {#if !shown.includes('open-map-folder')}
            <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.openFolder()}>
              <FolderOpen size={14} aria-hidden="true" />{t.ctaOpenFolder}
            </button>
          {/if}
        </div>
      </section>

      <!-- Right column: waiting share action first, then stats, preview lines, share receipt -->
      <section class="split-right">
        {#if priorityShare}
          {@render shareSection()}
        {/if}

        {#if statCells.length > 0}
          <div class={['stat-grid', statCells.length === 3 ? 'cols-3' : statCells.length === 1 ? 'cols-1' : statCells.length > 3 && statCells.length % 2 === 1 ? 'cols-odd' : '']}>
            {#each statCells as cell (cell.key)}
              <div class="stat-cell">
                <span class="stat-label">{cell.label}</span>
                <span class={['stat-num', cell.tone === 'ok' ? 'is-ok' : cell.tone === 'warn' ? 'is-warn' : '']}>{cell.value}</span>
              </div>
            {/each}
          </div>
        {/if}

        {#if done.picture}
          <section class="plate done-picture" aria-label={t.donePictureTitle}>
            <PictureLook
              picture={done.picture}
              {locale}
              label={t.donePictureTitle}
              heading={t.donePictureTitle}
              badge={donePictures > 0 ? fmt(t.stageUnitPictures, { n: num.format(donePictures) }) : ''}
              maxHeight={200}
              compact
              embedded
              showLeftSummary={false}
            />
          </section>
        {/if}

        <!-- Pictures that stayed original: retry reading them, or switch AI if the current one cannot see -->
        {#if done.picturesUnread && done.picturesUnread.count > 0}
          {@const unreadPics = done.picturesUnread}
          <div class="plate plate-pad unread-pic-card">
            <h2 class="section-title">{fmt(t.picturesUnreadTitle, { n: num.format(unreadPics.count) })}</h2>
            {#if !unreadPics.sees}
              <div class="unread-blind-copy">
                <p class="fact-line">{t.picturesUnreadBlind}</p>
                <p class="fact-line subtle">{t.picturesVisionHint}</p>
              </div>
              <div class="action-bar">
                <button type="button" class="btn btn-secondary" onclick={() => onOpenAiSettings?.()}>
                  <Cable size={16} aria-hidden="true" />{t.ctaChangeAi}
                </button>
              </div>
              {#if unreadPics.problem}{@render problem(unreadPics.problem)}{/if}
            {:else}
              <div class="action-bar">
                <button
                  type="button"
                  class="btn btn-secondary"
                  disabled={busy || (!unreadPics.cost && !unreadPics.problem)}
                  onclick={() => void flow.readPictures?.()}
                >
                  <RefreshCw size={16} aria-hidden="true" />{t.ctaReadPictures}
                </button>
                {#if !unreadPics.problem}
                  <span class="action-note">{unreadPics.cost ? priceNote(unreadPics.cost, locale, t) : t.pricing}</span>
                {/if}
              </div>
              {#if unreadPics.problem}{@render problem(unreadPics.problem)}{/if}
            {/if}
          </div>
        {/if}

        <!-- What nobody read over, by the button that has it read -->
        {#if done.review && !shown.includes('review')}
          <div class="plate plate-pad review-card">
            <h2 class="section-title">{done.older ? t.v20ReviewCardTitle : fmt(t.unreadTitle, { n: num.format(done.unread) })}</h2>
            <div class="action-bar">
              <button type="button" class="btn btn-secondary" disabled={waits('review')} onclick={() => void runAction('review')}>
                <SearchCheck size={16} aria-hidden="true" />{done.review.rest ? fmt(t.ctaReviewRest, { n: num.format(done.unread) }) : t.ctaReviewAll}
              </button>
            </div>
            {@render cost(done.review)}
          </div>
        {/if}

        <!-- After a pack-only map job, translate only the remaining lines into a map copy -->
        {#if done.expandMap}
          <div class="plate plate-pad expand-card">
            <div class="expand-head">
              <h2 class="section-title">{expandTitle}</h2>
              <span class="pill">{fmt(t.stageUnitLines, { n: num.format(done.expandMap.lines) })}</span>
            </div>
            {#if expandStayItems.length > 0}
              <p class="expand-stays">
                {#each expandStayItems.slice(0, 4) as entry, sIdx (entry.key)}
                  {#if sIdx > 0}<span class="stay-sep" aria-hidden="true">·</span>{/if}
                  <span class="stay-token">{entry.text}</span>
                {/each}
                {#if expandStayTail}
                  <span class="stay-token subtle">{expandStayTail}</span>
                {/if}
              </p>
            {/if}
            <p class="fact-line">{t.expandMapMeta}</p>
            <div class="action-bar">
              <button
                type="button"
                class="btn btn-secondary"
                disabled={busy || (!done.expandMap.cost && !done.expandMap.problem)}
                onclick={() => void flow.expandToCopy?.()}
              >
                <MapIcon size={16} aria-hidden="true" />{fmt(t.ctaExpandMap, { n: num.format(done.expandMap.lines) })}
              </button>
            </div>
            {@render cost(done.expandMap)}
          </div>
        {/if}

        <!-- Real result lines from this job -->
        {#if previewSamples.length > 0}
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

        {#if !priorityShare}
          {@render shareSection()}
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

{#snippet shareSection()}
  {#if done}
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
      <form class="plate plate-pad rename-plate is-priority" onsubmit={submitName}>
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
          <div class="share-text">
            <span class="sub-copy">{hold(done.share)}</span>
            {#if done.share.problem?.detail}<RawError detail={done.share.problem.detail} label={t.rawDetails} />{/if}
          </div>
        </div>
        <button type="button" class="btn btn-sm btn-secondary" disabled={busy} onclick={() => void flow.share()}>{t.shareRetryNow}</button>
      </div>
    {:else if done.share.state === 'failed'}
      <div class="notice-box is-warn">
        <CircleAlert size={18} class="warning-text" aria-hidden="true" />
        <div class="notice-box-body">
          <strong class="notice-box-title">{t.shareFailedTitle}</strong>
          {#if done.share.problem}<span class="notice-box-sub">{problemText(done.share.problem.code, t, done.share.problem.detail)}</span>{/if}
          {#if done.share.problem}<RawError detail={done.share.problem.detail} label={t.rawDetails} />{/if}
          <div class="action-bar">
            <button type="button" class="btn btn-sm btn-secondary" disabled={busy} onclick={() => void flow.share()}>{t.shareRetryNow}</button>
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
        <button type="button" class="btn btn-sm btn-secondary" disabled={busy} onclick={() => void flow.share()}>{t.shareNow}</button>
      </div>
    {/if}
  {/if}
{/snippet}

{#snippet problem(what: Problem)}
  <div class="notice-box is-danger" role="alert">
    <CircleAlert size={18} class="danger-text" aria-hidden="true" />
    <div class="notice-box-body">
      <strong class="notice-box-title">{problemText(what.code, t, what.detail)}</strong>
      <RawError detail={what.detail} label={t.rawDetails} />
    </div>
  </div>
{/snippet}

{#snippet cost(asked: { cost: Cost | null; problem: Problem | null })}
  {#if asked.problem}
    {@render problem(asked.problem)}
  {:else}
    <p class="action-note">{asked.cost ? priceNote(asked.cost, locale, t) : t.pricing}</p>
  {/if}
{/snippet}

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
  .pack-anchor-title-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; min-width: 0; }
  .pack-anchor-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); }
  .progress-stack { display: flex; flex-direction: column; gap: 8px; max-width: 420px; }
  .pack-only-facts { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .utility-links {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 2px 4px;
    margin-inline-start: -8px;
  }
  .utility-links :global(.btn-ghost) { padding: 0 8px; gap: 5px; font-size: var(--fs-xs); font-weight: 560; }
  .utility-links.is-quad {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, max-content));
    gap: 2px 16px;
  }
  .utility-links.is-quad :global(.btn-ghost) { justify-content: flex-start; }
  .review-card { display: flex; flex-direction: column; gap: 10px; }
  .unread-pic-card { display: flex; flex-direction: column; gap: 10px; }
  .unread-blind-copy { display: flex; flex-direction: column; gap: 3px; }
  .unread-pic-card :global(.action-note) { margin: 0; }
  .expand-card { display: flex; flex-direction: column; gap: 8px; }
  .expand-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 8px; }
  .expand-stays { margin: 0; display: flex; flex-wrap: wrap; align-items: baseline; column-gap: 6px; row-gap: 2px; font-size: var(--fs-sm); color: var(--fg-2); font-variant-numeric: tabular-nums; }
  .stay-token { white-space: nowrap; }
  .stay-sep { color: var(--fg-faint); }
  .behind-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 6px; font-size: var(--fs-sm); color: var(--fg-2); }
  .behind-list li { display: flex; align-items: center; gap: 8px; }
  .behind-list li.saved-file { flex-wrap: wrap; column-gap: 8px; row-gap: 0; }
  .saved-file .name-original { min-width: 0; overflow-wrap: anywhere; }
  .saved-to { color: var(--fg-muted); white-space: nowrap; }
  .left-item { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .left-item strong { font-size: var(--fs-sm); color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .stat-grid.cols-3 { grid-template-columns: repeat(3, minmax(0, 1fr)); }
  .stat-grid.cols-1 { grid-template-columns: minmax(0, 1fr); }
  .stat-grid.cols-odd > :first-child { grid-column: 1 / -1; }

  .done-picture { overflow: hidden; display: flex; flex-direction: column; }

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
  .rename-plate.is-priority {
    border-color: color-mix(in srgb, var(--cream) 45%, var(--line));
    background: var(--cream-soft);
  }
  .rename-plate.is-priority .text-input { background: var(--bg); }
  .rename-title { font-size: var(--fs-base); color: var(--fg); }
  .rename-row { display: flex; flex-wrap: wrap; gap: 8px; }
  .rename-row .text-input { flex: 1 1 200px; }
  .spent-foot { justify-content: flex-end; }

  @media (max-height: 620px) {
    .preview-list .preview-row:nth-child(n+3) { display: none; }
  }
</style>
