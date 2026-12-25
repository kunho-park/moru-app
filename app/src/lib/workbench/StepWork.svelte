<script lang="ts">
  import { BookOpen, Check, CircleAlert, Clock, Globe, HardDriveDownload, Info, LoaderCircle, MonitorCheck, Pause, Play, SlidersHorizontal, Square, TriangleAlert, WifiOff } from '@lucide/svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import { copy as baseCopy } from './copy';
  import type { Flow, LiveLine, StageView } from './flow';
  import { aiDisplayName, fixCategoryLabel, flowCopy, fmt, problemText, signInCauseText, stageLabel, withInstrument } from './flowCopy';
  import { duration, price } from './flowFigures';
  import { aiBillingNote, formatCapLine, formatCountdown, formatOfferPrice, formatOfferTime, priceNote, wholeRunProgress, workRecoveryAction } from './flowView';
  import type { Locale } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { modelName, providerName } from './providers';
  import ProgressBar from './ProgressBar.svelte';
  import RawError from './RawError.svelte';
  import { fixReason } from './reviewText';

  let {
    flow,
    locale,
    onInspect,
    onRequestCancel,
  }: {
    flow: Flow;
    locale: Locale;
    onInspect: () => void;
    onRequestCancel?: () => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let work = $derived(flow.work);
  let num = $derived(new Intl.NumberFormat(locale));
  let chosenTab = $state<'all' | 'terms' | 'fixes' | null>(null);

  const clock = createSubscriber((update) => {
    const timer = setInterval(update, 5000);
    return () => clearInterval(timer);
  });
  let now = $derived.by(() => {
    if (work?.waiting?.at) clock();
    return Date.now();
  });

  let progress = $derived(work ? wholeRunProgress(work) : null);
  let pct = $derived(progress !== null ? Math.round(progress * 100) : null);
  let recovery = $derived(work ? workRecoveryAction(work, locale, t) : { kind: 'none' as const });
  let signIn = $derived(work?.signIn ?? null);
  let signingIn = $derived(signIn !== null && signIn.step !== 'failed' && signIn.step !== 'cancelled');

  let headline = $derived.by(() => {
    if (!work) return '';
    if (signingIn) return t.connectBrowserTitle;
    if (recovery.kind !== 'none') return recovery.title;
    if (work.job.status === 'queued') return t.workQueuedTitle;
    if (work.job.status === 'finishing') return work.at === 'share' ? t.workShareTitle : work.at === 'place' ? t.workPlaceTitle : t.workFinishingTitle;
    if (work.at === 'pictures') return t.workPicturesTitle;
    if (work.at === 'brief') return t.workBriefTitle;
    if (work.at === 'terms') return t.workTermsTitle;
    if (work.at === 'review') return t.workReviewingTitle;
    if (work.at === 'redo') return t.workRedoTitle;
    if (work.at === 'place') return t.workPlaceTitle;
    if (work.at === 'share') return t.workShareTitle;
    if (work.starting) return t.workStartingTitle;
    return t.workWorkingTitle;
  });

  let barTone = $derived(
    recovery.kind === 'fix' && recovery.tone === 'danger' ? 'is-danger'
      : recovery.kind === 'fix' || recovery.kind === 'resume-other' || recovery.kind === 'check-now' ? 'is-warn'
      : work?.job.status === 'paused' ? 'is-info'
      : ''
  );

  let termsList = $derived(work?.terms ?? []);
  let readingList = $derived(work?.reading ?? []);
  let hasTermsTab = $derived(termsList.length > 0);
  let hasFixesTab = $derived((work?.fixes ?? 0) > 0 || work?.at === 'review' || work?.at === 'redo' || (work?.live.length ?? 0) > 0);

  let streamTab = $derived.by<'all' | 'terms' | 'fixes'>(() => {
    if (chosenTab === 'terms' && hasTermsTab) return 'terms';
    if (chosenTab === 'fixes' && hasFixesTab) return 'fixes';
    if (chosenTab === 'all') return 'all';
    if (work && (work.at === 'review' || work.at === 'redo') && work.fixes > 0) return 'fixes';
    if (work && work.at === 'terms' && work.live.length === 0 && termsList.length > 0) return 'terms';
    return 'all';
  });

  // Never render thousands of live lines; show the latest 4 (3 on short viewports via CSS).
  let shownLines = $derived.by((): LiveLine[] => {
    if (!work) return [];
    const list = streamTab === 'fixes' ? work.live.filter((line) => line.kind === 'fix') : work.live;
    return list.slice(0, 4);
  });

  let picturesStage = $derived(work?.stages.find((stage) => stage.id === 'pictures') ?? null);
  let termsStage = $derived(work?.stages.find((stage) => stage.id === 'terms') ?? null);
  let switchedModels = $derived(work ? Object.values(work.switched).filter(Boolean) : []);
  let progressFacts = $derived.by(() => {
    if (!work) return [];
    const items: string[] = [];
    if (work.job.lines) items.push(fmt(t.linesCount, { done: num.format(work.job.lines.done), total: num.format(work.job.lines.total) }));
    if (work.linesPerMinute && recovery.kind === 'none') items.push(fmt(t.speedPerMin, { n: num.format(Math.round(work.linesPerMinute)) }));
    if (work.cost.spentUsd > 0) {
      const sp = price(work.cost.spentUsd, locale);
      items.push(fmt(t.spentSoFar, { about: sp.about, usd: sp.usd }));
    }
    return items;
  });

  /** Finished stage shows only its count (the check mark is already on the left icon). */
  function stageCount(stage: StageView): string {
    if (stage.state === 'todo') return '';
    if (stage.state === 'done') {
      const count = stage.done || stage.total;
      if (stage.id === 'pictures' && count > 0) return fmt(t.stageUnitPictures, { n: num.format(count) });
      if (count <= 1) return '';
      if (stage.id === 'terms') return fmt(t.stageUnitTerms, { n: num.format(count) });
      if (stage.id === 'review') return fmt(t.stageUnitScenes, { n: num.format(count) });
      return fmt(t.stageUnitLines, { n: num.format(count) });
    }
    if (stage.id === 'pictures' && stage.total > 0) return `${num.format(stage.done)} / ${num.format(stage.total)}`;
    if (stage.total > 1) return `${num.format(stage.done)} / ${num.format(stage.total)}`;
    return '';
  }

  function runRecovery() {
    if (!work || recovery.kind === 'none') return;
    if (recovery.kind === 'fix') void flow.fix();
    else if (recovery.kind === 'resume-other') void flow.resumeWith(recovery.provider);
    else void flow.resume();
  }
</script>

{#if work}
  <main class="stage-wrap is-centered work-stage-wrap">
    <div class="split-stage is-work stage-enter">
      <!-- Left column: whole-run progress, headline, window-close fact, actions, 7-stage spine -->
      <section class={['split-left', { 'is-recovery': recovery.kind !== 'none' }]}>
        <div class="head-stack">
          <div class="percent-row">
            {#if recovery.kind !== 'none'}
              <div class={['emblem-box compact-emblem', `is-${recovery.tone}`]}>
                {#if work.waiting?.why === 'network'}
                  <WifiOff size={22} strokeWidth={1.7} aria-hidden="true" />
                {:else if work.waiting}
                  <Clock size={22} strokeWidth={1.7} aria-hidden="true" />
                {:else if recovery.kind === 'resume'}
                  <Pause size={22} strokeWidth={1.7} aria-hidden="true" />
                {:else if recovery.tone === 'danger'}
                  <CircleAlert size={22} strokeWidth={1.7} aria-hidden="true" />
                {:else}
                  <TriangleAlert size={22} strokeWidth={1.7} aria-hidden="true" />
                {/if}
              </div>
            {/if}
            {#if pct !== null}
              <span class="hero-percent">{pct}%</span>
              {#if work.job.minutesLeft && recovery.kind === 'none'}
                <span class="fact-line">{fmt(t.timeLeft, { time: duration(work.job.minutesLeft, locale) })}</span>
              {/if}
            {/if}
          </div>
          <h1 class={pct !== null ? 'hero-title-sm' : 'hero-title'}>{headline}</h1>
          {#if recovery.kind === 'fix' && recovery.sub}
            <p class="sub-copy">{recovery.sub}</p>
          {:else if work.waiting}
            <p class="sub-copy">
              {work.waiting.sure
                ? fmt(t.waitUntilExact, { time: formatCountdown(work.waiting.at, now, locale) })
                : fmt(t.waitUntilUnsure, { time: formatCountdown(work.waiting.at, now, locale) })}
            </p>
          {/if}
        </div>

        <div class="progress-stack">
          <ProgressBar value={progress ?? (work.starting && recovery.kind === 'none' ? null : 0)} label={headline} tone={barTone} />
          {#if progressFacts.length > 0}
            <div class="fact-line">
              {#each progressFacts as item, idx (idx)}
                {#if idx > 0}<span class="fact-dot" aria-hidden="true"></span>{/if}
                <span>{item}</span>
              {/each}
            </div>
          {/if}
        </div>

        {#if work.slowed && recovery.kind === 'none'}
          <div class="notice-box is-info">
            <Info size={18} class="info-ic" aria-hidden="true" />
            <div class="notice-box-body">
              <span class="notice-box-sub">{fmt(t.slowedBanner, { n: num.format(work.slowed.atOnce) })}</span>
            </div>
          </div>
        {/if}

        {#if switchedModels.length > 0}
          <div class="notice-box is-info">
            <Info size={18} class="info-ic" aria-hidden="true" />
            <div class="notice-box-body">
              <span class="notice-box-sub">{fmt(t.switchedNotice, { model: withInstrument(modelName(switchedModels[0]!), locale) })}</span>
            </div>
          </div>
        {/if}

        {#if work.rest && recovery.kind !== 'none'}
          <div class="plate plate-pad cost-callout">
            <strong>{formatOfferPrice(work.rest.cost, locale, t).primary}</strong>
            <span class="fact-line">{formatCapLine(work.rest.cost, t)}</span>
          </div>
        {/if}

        {#if work.problem}
          {@render problem(problemText(work.problem.code, t, work.problem.detail), work.problem.detail)}
        {:else if signIn?.step === 'failed'}
          {@render problem(signInCauseText(signIn.cause, t, baseCopy(locale)), signIn.detail)}
        {:else if signingIn}
          <!-- What was wrong is being put right. -->
        {:else if work.need?.problem?.detail}
          <RawError detail={work.need.problem.detail} label={t.rawDetails} />
        {:else if work.waiting?.problem?.detail}
          <RawError detail={work.waiting.problem.detail} label={t.rawDetails} />
        {/if}

        <!-- Consistent left-column commit anchor -->
        {#if signingIn}
          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-secondary" onclick={() => flow.cancelSignIn()}>
              <LoaderCircle size={17} class="spin" aria-hidden="true" />{t.cancelSignIn}
            </button>
          </div>
        {:else if recovery.kind !== 'none'}
          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-primary" onclick={runRecovery}>
              {#if recovery.kind === 'resume'}<Play size={17} aria-hidden="true" />{/if}
              {recovery.label}
            </button>
            {#if recovery.kind === 'resume-other'}
              <button type="button" class="btn btn-secondary" onclick={() => void flow.resume()}>{t.ctaCheckNow}</button>
            {:else if work.job.status !== 'stopped'}
              <button type="button" class="btn btn-danger-ghost" onclick={() => onRequestCancel ? onRequestCancel() : void flow.cancel()}>
                {t.ctaStop}
              </button>
            {/if}
          </div>
          {#if recovery.kind === 'resume-other' && work.job.status !== 'stopped'}
            <div class="quiet-stop">
              <button type="button" class="btn btn-sm btn-danger-ghost" onclick={() => onRequestCancel ? onRequestCancel() : void flow.cancel()}>
                <Square size={13} aria-hidden="true" />{t.ctaStop}
              </button>
            </div>
          {/if}
          {#if work.waiting}
            <div class="plate auto-resume-row">
              <div class="switch-row">
                <span class="switch-label">{t.waitGoesOnToggle}</span>
                <button type="button" class="switch-btn" role="switch" aria-label={t.waitGoesOnToggle}
                  aria-checked={work.goesOn} onclick={() => void flow.setGoesOn(!work.goesOn)}></button>
              </div>
            </div>
          {/if}
        {:else}
          <div class="reassure-bar">
            <MonitorCheck size={15} aria-hidden="true" />
            <span>{flow.runsWithoutWindow ? t.reassureBackground : t.reassureKeepOpen}</span>
          </div>

          <div class="action-bar">
            <button type="button" class="btn btn-secondary" disabled={work.stopping !== null || work.job.status === 'finishing'}
              onclick={() => void flow.pause()}>
              <Pause size={16} aria-hidden="true" />{work.stopping === 'pause' ? t.ctaPausing : t.ctaPause}
            </button>
            <button type="button" class="btn btn-ghost" onclick={onInspect}>
              <SlidersHorizontal size={16} aria-hidden="true" />{t.ctaInspect}
            </button>
            <button type="button" class="btn btn-danger-ghost" disabled={work.stopping === 'cancel' || work.job.status === 'finishing'}
              onclick={() => onRequestCancel ? onRequestCancel() : void flow.cancel()}>
              <Square size={14} aria-hidden="true" />{work.stopping === 'cancel' ? t.ctaCancelling : t.ctaStop}
            </button>
          </div>
        {/if}

        <!-- 7-stage spine: check mark once on the left, unit count on the right -->
        <ol class="milestone-list" aria-label={t.stepWork}>
          {#each work.stages as stage (stage.id)}
            {@const isWarn = stage.state === 'doing' && recovery.kind !== 'none'}
            {@const countText = stageCount(stage)}
            <li class={['milestone-row', { 'is-done': stage.state === 'done', 'is-active': stage.state === 'doing' && !isWarn, 'is-warn': isWarn }]}>
              <span class="milestone-icon" aria-hidden="true">
                {#if stage.state === 'done'}
                  <Check size={15} class="ok-text stage-check" strokeWidth={2.2} />
                {:else if stage.state === 'doing'}
                  <span class={['milestone-dot-active', { 'is-warn': isWarn }]}></span>
                {:else}
                  <span class="milestone-dot-idle"></span>
                {/if}
              </span>
              <span>{work.job.pack.map && stage.id === 'place' ? (work.job.way === 'pack' ? t.stage_place_pack : t.stage_place_map) : stageLabel(stage.id, t)}</span>
              <span class="milestone-count">
                {#if countText}<span>{countText}</span>{/if}
                {#if stage.id === 'pictures' && stage.unread}
                  {#if countText}<span class="milestone-sep" aria-hidden="true">·</span>{/if}
                  <span class="milestone-unread">{fmt(t.picturesUnreadCount, { n: num.format(stage.unread) })}</span>
                {/if}
              </span>
            </li>
          {/each}
        </ol>
      </section>

      <!-- Right column: Living Workshop — real content for every stage -->
      <section class="split-right">
        {#if recovery.kind !== 'none' && work.others.length > 0}
          <div class="plate plate-pad alt-ai-panel">
            <h2 class="alt-heading">{t.otherAisTitle}</h2>
            <div class="choice-stack">
              {#each work.others as { ai, cost, minutes } (ai.provider)}
                <div class="alt-ai-row">
                  <div class="choice-text">
                    <span class="choice-title">{aiDisplayName(ai.provider, t, providerName)}</span>
                    <span class="choice-sub">
                      {cost.payer.kind === 'key' || cost.payer.kind === 'organization' ? priceNote(cost, locale, t) : aiBillingNote(ai, t)}{minutes ? ` · ${formatOfferTime(minutes, locale, t)}` : ''}
                    </span>
                  </div>
                  <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.resumeWith(ai.provider)}>
                    {t.ctaContinueWithThis}
                  </button>
                </div>
              {/each}
            </div>
          </div>
        {/if}

        <div class="workshop-panel">
          <div class="workshop-head">
            <div class="crew-strip">
              {#if (work.crew.pictures ?? 0) > 0}<span class="crew-badge"><i class="crew-dot t5"></i>{fmt(t.crewPictures, { n: work.crew.pictures ?? 0 })}</span>{/if}
              {#if work.crew.translate > 0}<span class="crew-badge"><i class="crew-dot t1"></i>{fmt(t.crewActive, { n: work.crew.translate })}</span>{/if}
              {#if work.crew.review > 0}<span class="crew-badge"><i class="crew-dot t2"></i>{fmt(t.crewReview, { n: work.crew.review })}</span>{/if}
              {#if work.crew.terms > 0}<span class="crew-badge"><i class="crew-dot t3"></i>{fmt(t.crewTerms, { n: work.crew.terms })}</span>{/if}
              {#if work.crew.redo > 0}<span class="crew-badge"><i class="crew-dot t4"></i>{fmt(t.crewRedo, { n: work.crew.redo })}</span>{/if}
              {#if (work.crew.pictures ?? 0) + work.crew.translate + work.crew.review + work.crew.terms + work.crew.redo === 0}
                <span class="crew-badge">
                  {#if work.starting || work.job.status === 'running' || work.job.status === 'finishing'}
                    <LoaderCircle size={13} class="spin" aria-hidden="true" />
                  {/if}
                  {work.at ? stageLabel(work.at, t) : work.job.pack.name}
                </span>
              {/if}
            </div>

            {#if hasTermsTab || hasFixesTab}
              <div class="seg-tabs" role="tablist">
                <button type="button" role="tab" aria-selected={streamTab === 'all'} class={['seg-tab', { 'is-active': streamTab === 'all' }]}
                  onclick={() => (chosenTab = 'all')}>
                  {t.tabLiveLines}
                </button>
                {#if hasTermsTab}
                  <button type="button" role="tab" aria-selected={streamTab === 'terms'} class={['seg-tab', { 'is-active': streamTab === 'terms' }]}
                    onclick={() => (chosenTab = 'terms')}>
                    <span>{t.tabLiveTerms}</span><span class="tab-n">{num.format(termsList.length)}</span>
                  </button>
                {/if}
                {#if hasFixesTab}
                  <button type="button" role="tab" aria-selected={streamTab === 'fixes'} class={['seg-tab', { 'is-active': streamTab === 'fixes' }]}
                    onclick={() => (chosenTab = 'fixes')}>
                    <span>{t.tabLiveFixes}</span>{#if work.fixes > 0}<span class="tab-n">{num.format(work.fixes)}</span>{/if}
                  </button>
                {/if}
              </div>
            {/if}
          </div>

          {#if work.files.length > 0}
            <div class="active-lanes-strip">
              {#each work.files.slice(0, 4) as file (file.path)}
                <span class="lane-pill" title={file.path}>
                  <span class="lane-file">{laneName(file.path, locale)}</span>
                  <span class="lane-num">{num.format(file.done)} / {num.format(file.total)}</span>
                </span>
              {/each}
            </div>
          {/if}

          <div class="stream-list" aria-live="polite">
            {#if streamTab === 'terms'}
              {#if termsList.length > 0}
                <div class="term-stream">
                  {#each termsList.slice(0, 10) as term (term.source)}
                    <div class="term-row line-arrive">
                      <span class="term-src name-original">{term.source}</span>
                      <span class="term-arrow" aria-hidden="true">→</span>
                      <span class="term-dst">
                        {#if term.before}<s class="diff-old">{term.before}</s>{/if}
                        {term.target ?? '…'}
                        {#if term.why}<span class="term-why">{term.why}</span>{/if}
                      </span>
                      {#if term.rows > 0}
                        <span class="term-rows">{fmt(t.stageUnitLines, { n: num.format(term.rows) })}</span>
                      {/if}
                    </div>
                  {/each}
                </div>
              {:else}
                <div class="stage-sheet">
                  <span class="fact-line">{t.liveEmpty}</span>
                </div>
              {/if}

            {:else if streamTab === 'fixes'}
              {#if shownLines.length === 0}
                <div class="stream-empty">{t.liveFixesEmpty}</div>
              {:else}
                {#each shownLines as line (line.id)}
                  {@render streamItem(line)}
                {/each}
              {/if}

            {:else}
              <!-- Finishing stage: files going into the game & moru.gg link -->
              {#if work.finishing || work.job.status === 'finishing' || work.at === 'place' || work.at === 'share'}
                <div class="stage-sheet">
                  <div class="finish-step-list">
                    <div class="finish-step">
                      <HardDriveDownload size={16} class={work.finishing?.place.state === 'done' ? 'ok-text' : 'cream-ic'} aria-hidden="true" />
                      <div class="finish-step-text">
                        <strong>{work.job.pack.map ? (work.job.way === 'pack' ? t.stage_place_pack : t.stage_place_map) : stageLabel('place', t)}</strong>
                        <span class="fact-line">{work.finishing?.copy?.directory ?? work.job.pack.name}</span>
                        {#if work.finishing?.files.length}
                          <ul class="placed-files">
                            {#each work.finishing.files.slice(0, 5) as file (file)}
                              <li class="line-arrive truncate" title={file}><Check size={12} class="ok-text" aria-hidden="true" />{file}</li>
                            {/each}
                          </ul>
                        {/if}
                      </div>
                      {#if work.finishing?.place.state === 'done'}
                        <Check size={15} class="ok-text" aria-hidden="true" />
                      {:else}
                        <LoaderCircle size={15} class="spin subtle" aria-hidden="true" />
                      {/if}
                    </div>
                    {#if work.stages.some((s) => s.id === 'share')}
                      <div class="finish-step">
                        <Globe size={16} class={work.finishing?.share.state === 'done' ? 'ok-text' : 'cream-ic'} aria-hidden="true" />
                        <div class="finish-step-text">
                          <strong>{stageLabel('share', t)}</strong>
                          {#if work.finishing?.share.url}
                            <span class="fact-line mono">{work.finishing.share.url}</span>
                          {/if}
                        </div>
                        {#if work.finishing?.share.state === 'done'}
                          <Check size={15} class="ok-text" aria-hidden="true" />
                        {:else if work.finishing?.share.state === 'doing'}
                          <LoaderCircle size={15} class="spin subtle" aria-hidden="true" />
                        {:else}
                          <span class="fact-line">{t.job_queued}</span>
                        {/if}
                      </div>
                    {/if}
                  </div>
                </div>
              {/if}

              <!-- Live translated lines & corrections -->
              {#if shownLines.length > 0}
                {#each shownLines as line (line.id)}
                  {@render streamItem(line)}
                {/each}

              <!-- Pictures reading stage -->
              {:else if work.at === 'pictures'}
                <div class="stage-sheet pictures-sheet">
                  <div class="pictures-sheet-head">
                    <span class="stage-pulse">
                      <LoaderCircle size={16} class="spin" aria-hidden="true" />
                      <span class="pictures-count-group">
                        <span>
                          {picturesStage && picturesStage.total > 0
                            ? fmt(t.picturesReadingLabel, { done: num.format(picturesStage.done), total: num.format(picturesStage.total) })
                            : work.job.pack.name}
                        </span>
                        {#if picturesStage?.unread}
                          <span class="pill pill-warn pictures-unread-pill">{fmt(t.picturesUnreadCount, { n: num.format(picturesStage.unread) })}</span>
                        {/if}
                      </span>
                    </span>
                    {#if picturesStage && picturesStage.total > 0}
                      <span class="fact-line">{Math.round((picturesStage.done / picturesStage.total) * 100)}%</span>
                    {/if}
                  </div>
                  {#if picturesStage && picturesStage.total > 0}
                    <div class="progress-track pic-stage-track">
                      <div class="progress-fill" style:width={`${Math.min(100, Math.round((picturesStage.done / picturesStage.total) * 100))}%`}></div>
                    </div>
                  {/if}
                </div>

              <!-- Terms stage before first translated line -->
              {:else if work.at === 'terms'}
                <div class="stage-sheet">
                  {#if termsStage && termsStage.total > 0}
                    <div class="stage-sheet-head">
                      <span class="eyebrow">{fmt(t.termsDecidingLabel, { done: num.format(termsStage.done), total: num.format(termsStage.total) })}</span>
                    </div>
                  {/if}
                  {#if termsList.length > 0}
                    <div class="term-stream compact">
                      {#each termsList.slice(0, 8) as term (term.source)}
                        <div class="term-row line-arrive">
                          <span class="term-src name-original">{term.source}</span>
                          <span class="term-arrow" aria-hidden="true">→</span>
                          <span class="term-dst">
                        {#if term.before}<s class="diff-old">{term.before}</s>{/if}
                        {term.target ?? '…'}
                        {#if term.why}<span class="term-why">{term.why}</span>{/if}
                      </span>
                        </div>
                      {/each}
                    </div>
                  {:else if work.brief}
                    {@render briefBlock(work.brief)}
                  {:else if readingList.length > 0}
                    {@render readingBlock(readingList, t.readingLabel)}
                  {:else}
                    <div class="stage-pulse">
                      <LoaderCircle size={16} class="spin" aria-hidden="true" />
                      <span>{work.job.pack.name}</span>
                    </div>
                  {/if}
                </div>

              <!-- Brief / initial reading stage -->
              {:else if work.brief}
                <div class="stage-sheet">
                  {@render briefBlock(work.brief)}
                </div>
              {:else if readingList.length > 0}
                <div class="stage-sheet">
                  {@render readingBlock(readingList, work.at === 'translate' ? t.translatingBatchLabel : t.readingLabel)}
                </div>
              {:else}
                <div class="stage-sheet">
                  <div class="stage-pulse">
                    <LoaderCircle size={16} class="spin" aria-hidden="true" />
                    <span>{work.at ? stageLabel(work.at, t) : t.liveEmpty}</span>
                  </div>
                </div>
              {/if}
            {/if}
          </div>
        </div>
      </section>
    </div>
  </main>
{/if}

{#snippet problem(words: string, detail: string)}
  <div class="notice-box is-danger" role="alert">
    <CircleAlert size={18} class="danger-text" aria-hidden="true" />
    <div class="notice-box-body">
      <strong class="notice-box-title">{words}</strong>
      <RawError {detail} label={t.rawDetails} />
    </div>
  </div>
{/snippet}

{#snippet streamItem(line: LiveLine)}
  {@const reason = line.kind === 'fix' ? fixReason(line, fixCategoryLabel(line.category, t)) : null}
  <div class={['stream-item line-arrive', { 'is-fix': line.kind === 'fix' }]}>
    <div class="stream-meta">
      <span class="truncate" title={line.file}>{laneName(line.file, locale)}</span>
      {#if line.kind === 'fix'}
        <span class="pill pill-sage">{fixCategoryLabel(line.category, t)}</span>
      {/if}
    </div>
    <div class="stream-src">{line.source}</div>
    {#if line.kind === 'fix' && line.before}
      <div class="stream-diff">
        <span class="diff-old">{line.before}</span>
        <span class="stream-diff-new">
          <span class="diff-arrow" aria-hidden="true">→</span>
          <span class="diff-new">{line.text}</span>
        </span>
      </div>
      {#if reason}<div class="stream-reason">{reason}</div>{/if}
    {:else}
      <div class="stream-dst">{line.text}</div>
    {/if}
  </div>
{/snippet}

{#snippet briefBlock(brief: NonNullable<NonNullable<Flow['work']>['brief']>)}
  <div class="brief-block line-arrive">
    <div class="eyebrow"><BookOpen size={14} aria-hidden="true" />{t.briefAboutLabel}</div>
    {#if brief.about}<p class="brief-about">{brief.about}</p>{/if}
    {#if brief.voices.length > 0}
      <div class="brief-voices">
        <span class="eyebrow-xs">{t.briefVoicesLabel}</span>
        <ul class="voice-list">
          {#each brief.voices.slice(0, 5) as voice (voice.who)}
            <li><strong class="name-original">{voice.who}</strong><span>{voice.how}</span></li>
          {/each}
        </ul>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet readingBlock(items: NonNullable<NonNullable<Flow['work']>['reading']>, heading: string)}
  <div class="reading-block">
    <div class="eyebrow">
      <LoaderCircle size={13} class="spin" aria-hidden="true" />
      <span>{heading}</span>
    </div>
    <div class="reading-list">
      {#each items.slice(0, 4) as sample (sample.file + sample.key + sample.source)}
        <div class="reading-row line-arrive">
          {#if sample.file}<span class="reading-file truncate">{laneName(sample.file, locale)}</span>{/if}
          <span class="reading-src">{sample.source}</span>
        </div>
      {/each}
    </div>
  </div>
{/snippet}

<style>
  .split-left.is-recovery { gap: 14px; }
  .quiet-stop { display: flex; margin-inline-start: -12px; margin-top: -6px; }
  .head-stack { display: flex; flex-direction: column; gap: 6px; }
  .percent-row { display: flex; align-items: baseline; flex-wrap: wrap; gap: 10px 14px; }
  .percent-row :global(.hero-percent) { min-width: 3.1ch; }
  .compact-emblem { width: 46px; height: 46px; border-radius: 12px; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); }
  .progress-stack { display: flex; flex-direction: column; gap: 8px; }
  .notice-box :global(.info-ic) { color: var(--info); flex: none; margin-top: 2px; }
  .cost-callout { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
  .cost-callout strong { font-size: var(--fs-xl); font-variant-numeric: tabular-nums; }
  .reassure-bar {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius-control);
    background: var(--surface);
    border: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
    color: var(--fg-2);
    width: fit-content;
    max-width: 100%;
  }
  .reassure-bar :global(svg) { color: var(--sage); flex: none; }
  .auto-resume-row { overflow: hidden; }

  .milestone-list { display: flex; flex-direction: column; gap: 2px; margin: 4px 0 0; padding: 0; list-style: none; }
  .milestone-row { display: grid; grid-template-columns: 20px minmax(0, 1fr) minmax(6ch, auto); align-items: center; gap: 10px; padding: 6px 0; font-size: var(--fs-sm); color: var(--fg-subtle); }
  .milestone-row.is-done { color: var(--fg-muted); }
  .milestone-row.is-active { color: var(--fg); font-weight: 650; }
  .milestone-row.is-warn { color: var(--warn); font-weight: 650; }
  .milestone-icon { width: 18px; height: 18px; display: grid; place-items: center; }
  .milestone-dot-active { width: 8px; height: 8px; border-radius: var(--radius-full); background: var(--sage); }
  .milestone-dot-active.is-warn { background: var(--warn); }
  .milestone-dot-idle { width: 6px; height: 6px; border-radius: var(--radius-full); background: var(--line-strong); }
  .milestone-count { display: inline-flex; align-items: baseline; justify-content: flex-end; gap: 5px; font-size: var(--fs-xs); font-variant-numeric: tabular-nums; color: var(--fg-muted); text-align: end; }
  .milestone-sep { color: var(--fg-faint); }
  .milestone-icon :global(.stage-check) { animation: checkSettle 200ms var(--ease-ui) both; }
  @keyframes checkSettle { from { opacity: 0; transform: scale(0.8); } to { opacity: 1; transform: scale(1); } }

  .alt-ai-panel { display: flex; flex-direction: column; gap: 12px; flex: none; }
  .alt-heading { margin: 0; font-size: var(--fs-sm); font-weight: 650; color: var(--fg-2); }
  .alt-ai-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 12px 14px; border-radius: var(--radius-card); background: var(--bg-deep); border: 1px solid var(--line-soft); }

  .workshop-panel { background: var(--surface); border: 1px solid var(--line-soft); border-radius: var(--radius-stage); overflow: hidden; display: flex; flex-direction: column; flex: 1 1 auto; min-height: 0; }
  .workshop-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 16px; border-bottom: 1px solid var(--line-soft); background: var(--bg-deep); min-height: 52px; flex: none; }
  .crew-strip { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .crew-badge { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg-2); font-variant-numeric: tabular-nums; }
  .crew-dot { width: 7px; height: 7px; border-radius: var(--radius-full); }
  .crew-dot.t1 { background: var(--tone-1); }
  .crew-dot.t2 { background: var(--tone-2); }
  .crew-dot.t3 { background: var(--tone-3); }
  .crew-dot.t4 { background: var(--tone-4); }
  .crew-dot.t5 { background: var(--tone-5); }

  .seg-tabs { display: inline-flex; background: var(--surface); border: 1px solid var(--line-soft); border-radius: var(--radius-control); padding: 2px; gap: 2px; }
  .seg-tab { display: inline-flex; align-items: center; gap: 6px; min-height: 36px; padding: 0 11px; border-radius: 4px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .tab-n { color: var(--fg-subtle); }
  .seg-tab:hover { color: var(--fg); }
  .seg-tab.is-active { background: var(--surface-2); color: var(--fg); }

  .active-lanes-strip { display: flex; flex-wrap: wrap; gap: 6px; padding: 10px 16px; border-bottom: 1px solid var(--line-soft); flex: none; }
  .lane-pill { display: inline-flex; align-items: center; gap: 6px; padding: 4px 10px; border-radius: var(--radius-control); background: var(--bg-deep); border: 1px solid var(--line-soft); font-size: var(--fs-xs); color: var(--fg-2); font-variant-numeric: tabular-nums; max-width: 100%; }
  .lane-file { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 18ch; }
  .lane-num { min-width: 5.5ch; text-align: end; }

  .stream-list { display: flex; flex-direction: column; flex: 1 1 auto; min-height: 0; overflow-y: auto; scrollbar-width: thin; scrollbar-color: var(--line-strong) transparent; }
  .stream-empty { padding: 28px 20px; text-align: center; font-size: var(--fs-sm); color: var(--fg-muted); }
  .stream-item { padding: 12px 16px; display: flex; flex-direction: column; gap: 5px; border-bottom: 1px solid var(--line-soft); }
  .stream-item:last-child { border-bottom: none; }
  .stream-item.is-fix { background: var(--sage-soft); }
  .stream-item.is-fix :global(.pill-sage) { background: var(--surface); border: 1px solid color-mix(in srgb, var(--ok) 34%, transparent); }
  .stream-meta { display: flex; align-items: center; justify-content: space-between; gap: 8px; font-size: var(--fs-xs); color: var(--fg-muted); }
  .stream-src { font-size: var(--fs-sm); color: var(--fg-muted); font-family: var(--font-en); overflow-wrap: anywhere; }
  .stream-dst { font-size: var(--fs-base); font-weight: 560; color: var(--fg); overflow-wrap: anywhere; }
  .stream-diff { display: flex; flex-direction: column; gap: 3px; font-size: var(--fs-base); }
  .diff-old { font-size: var(--fs-sm); color: var(--fg-muted); text-decoration: line-through; overflow-wrap: anywhere; }
  .stream-diff-new { display: inline-flex; align-items: baseline; gap: 6px; }
  .diff-arrow { color: var(--ok); font-weight: 700; flex: none; }
  .diff-new { color: var(--fg); font-weight: 650; overflow-wrap: anywhere; }
  .stream-reason { font-size: var(--fs-xs); color: var(--fg-2); }

  .stage-sheet { padding: 16px; display: flex; flex-direction: column; gap: 14px; border-bottom: 1px solid var(--line-soft); }
  .stage-sheet:last-child { border-bottom: none; }
  .stage-sheet-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .stage-pulse { display: inline-flex; align-items: center; gap: 10px; font-size: var(--fs-sm); color: var(--fg-2); padding: 8px 0; }
  .pictures-sheet { padding: 20px 18px; gap: 12px; }
  .pictures-sheet-head { display: flex; align-items: center; justify-content: space-between; gap: 12px; }
  .pictures-sheet .stage-pulse { padding: 0; font-weight: 560; color: var(--fg); min-width: 0; }
  .pictures-count-group { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 6px 8px; min-width: 0; }
  .pictures-unread-pill { font-size: var(--fs-2xs); font-weight: 600; }
  .milestone-unread { color: var(--warn); font-weight: 560; }
  .pic-stage-track { height: 6px; }

  .brief-block { display: flex; flex-direction: column; gap: 12px; }
  .brief-about { margin: 0; font-size: var(--fs-base); color: var(--fg); line-height: var(--leading-body); }
  .brief-voices { display: flex; flex-direction: column; gap: 8px; }
  .eyebrow-xs { font-size: var(--fs-xs); font-weight: 650; color: var(--fg-muted); }
  .voice-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; border: 1px solid var(--line-soft); border-radius: var(--radius-card); overflow: hidden; }
  .voice-list li { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; padding: 8px 12px; background: var(--bg-deep); border-top: 1px solid var(--line-soft); font-size: var(--fs-xs); }
  .voice-list li:first-child { border-top: none; }
  .voice-list strong { color: var(--fg); font-weight: 600; flex: none; }
  .voice-list span { color: var(--fg-2); text-align: end; }

  .term-stream { display: flex; flex-direction: column; }
  .term-stream.compact { border: 1px solid var(--line-soft); border-radius: var(--radius-card); overflow: hidden; background: var(--bg-deep); }
  .term-row { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr) auto; align-items: baseline; gap: 8px 10px; padding: 10px 14px; border-top: 1px solid var(--line-soft); font-size: var(--fs-sm); }
  .term-row:first-child { border-top: none; }
  .term-src { color: var(--fg-muted); overflow-wrap: anywhere; }
  .term-arrow { color: var(--ok); font-weight: 700; }
  .term-dst { color: var(--fg); font-weight: 600; overflow-wrap: anywhere; }
  .term-rows { font-size: var(--fs-xs); color: var(--fg-subtle); font-variant-numeric: tabular-nums; white-space: nowrap; }

  .reading-block { display: flex; flex-direction: column; gap: 10px; }
  .reading-list { display: flex; flex-direction: column; gap: 8px; }
  .reading-row { display: flex; flex-direction: column; gap: 3px; padding: 10px 12px; border-radius: var(--radius-card); background: var(--bg-deep); border: 1px solid var(--line-soft); }
  .reading-file { font-size: var(--fs-xs); color: var(--fg-subtle); }
  .reading-src { font-family: var(--font-en); font-size: var(--fs-sm); color: var(--fg-2); overflow-wrap: anywhere; }

  .finish-step-list { display: flex; flex-direction: column; gap: 10px; }
  .finish-step { display: flex; align-items: center; gap: 12px; padding: 10px 12px; border-radius: var(--radius-card); background: var(--bg-deep); border: 1px solid var(--line-soft); }
  .finish-step :global(.cream-ic) { color: var(--cream); flex: none; }
  .finish-step-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1; }
  .finish-step-text strong { font-size: var(--fs-sm); color: var(--fg); }
  .term-why { display: block; font-size: var(--fs-xs); font-weight: 400; color: var(--fg-muted); overflow-wrap: anywhere; }
  .placed-files { list-style: none; margin: 4px 0 0; padding: 0; display: flex; flex-direction: column; gap: 3px; font-size: var(--fs-xs); color: var(--fg-muted); }
  .placed-files li { display: flex; align-items: center; gap: 6px; }
  .placed-files :global(svg) { flex: none; }

  .line-arrive { animation: lineArrive 180ms var(--ease-ui) both; }
  @keyframes lineArrive { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: translateY(0); } }

  @media (min-width: 741px) {
    .work-stage-wrap {
      flex: none;
      height: calc(100dvh - var(--chrome-h));
      max-height: calc(100dvh - var(--chrome-h));
      min-height: 0;
      overflow: hidden;
    }
    .split-stage.is-work {
      height: 100%;
      max-height: 100%;
      min-height: 0;
      align-items: center;
    }
    .split-stage.is-work > .split-left,
    .split-stage.is-work > .split-right {
      max-height: 100%;
      min-height: 0;
    }
    .split-stage.is-work > .split-left {
      overflow-y: auto;
      scrollbar-width: thin;
      scrollbar-color: var(--line-strong) transparent;
    }
    .split-stage.is-work > .split-right {
      overflow: hidden;
    }
  }
  @media (max-width: 960px) {
    .milestone-row { padding: 4px 0; }
    .stream-item { padding: 9px 14px; gap: 3px; }
  }
  @media (max-height: 620px) {
    .active-lanes-strip { padding: 8px 14px; }
  }
</style>
