<script lang="ts">
  import { Check, CircleAlert, Clock, Info, LoaderCircle, MonitorCheck, Pause, Play, SlidersHorizontal, Square, TriangleAlert, WifiOff } from '@lucide/svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import type { Flow, LiveLine, StageView } from './flow';
  import { aiDisplayName, fixCategoryLabel, flowCopy, fmt, problemText, stageLabel, withInstrument } from './flowCopy';
  import { duration, price } from './flowFigures';
  import { aiBillingNote, formatCapLine, formatCountdown, formatOfferPrice, formatOfferTime, wholeRunProgress, workRecoveryAction } from './flowView';
  import type { Locale } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { modelName, providerName } from './providers';
  import RawError from './RawError.svelte';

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
  let streamTab = $state<'all' | 'fixes'>('all');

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

  let headline = $derived.by(() => {
    if (!work) return '';
    if (recovery.kind !== 'none') return recovery.title;
    if (work.starting) return t.workStartingTitle;
    if (work.job.status === 'queued') return t.workQueuedTitle;
    if (work.job.status === 'finishing') return t.workFinishingTitle;
    if (work.at === 'review' || work.at === 'redo') return t.workReviewingTitle;
    return t.workWorkingTitle;
  });

  let barTone = $derived(
    recovery.kind === 'fix' && recovery.tone === 'danger' ? 'is-danger'
      : recovery.kind === 'fix' || recovery.kind === 'resume-other' || recovery.kind === 'check-now' ? 'is-warn'
      : work?.job.status === 'paused' ? 'is-info'
      : ''
  );

  // Never render thousands of live lines; show the latest 4 (3 on short viewports via CSS).
  let shownLines = $derived.by((): LiveLine[] => {
    if (!work) return [];
    const list = streamTab === 'fixes' ? work.live.filter((line) => line.kind === 'fix') : work.live;
    return list.slice(0, 4);
  });

  let switchedModels = $derived(work ? Object.values(work.switched).filter(Boolean) : []);

  function stageCount(stage: StageView): string {
    if (stage.total <= 0) return '';
    if (stage.total === 1) return stage.state === 'done' ? '✓' : '';
    return `${num.format(stage.done)} / ${num.format(stage.total)}`;
  }

  function runRecovery() {
    if (!work || recovery.kind === 'none') return;
    if (recovery.kind === 'fix') void flow.fix();
    else if (recovery.kind === 'resume-other') void flow.resumeWith(recovery.provider);
    else void flow.resume();
  }
</script>

{#if work}
  <main class="stage-wrap is-centered">
    <div class="split-stage stage-enter">
      <!-- Left column: whole-run progress, headline, truthful window-close bar, left-column CTA, 7-stage spine -->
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
          <div class="progress-track">
            <div class={['progress-fill', barTone]} style:width={`${pct ?? (work.starting ? 6 : 0)}%`}></div>
          </div>
          <div class="fact-line">
            {#if work.job.lines}
              <span>{fmt(t.linesCount, { done: num.format(work.job.lines.done), total: num.format(work.job.lines.total) })}</span>
            {/if}
            {#if work.linesPerMinute && recovery.kind === 'none'}
              <span class="fact-dot" aria-hidden="true"></span>
              <span>{fmt(t.speedPerMin, { n: num.format(Math.round(work.linesPerMinute)) })}</span>
            {/if}
            {#if work.cost.spentUsd > 0}
              {@const sp = price(work.cost.spentUsd, locale)}
              <span class="fact-dot" aria-hidden="true"></span>
              <span>{fmt(t.spentSoFar, { about: sp.about, usd: sp.usd })}</span>
            {/if}
          </div>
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

        {#if work.need?.problem?.detail}
          <RawError detail={work.need.problem.detail} label={t.rawDetails} />
        {:else if work.waiting?.problem?.detail}
          <RawError detail={work.waiting.problem.detail} label={t.rawDetails} />
        {:else if work.problem?.detail}
          <div class="notice-box is-danger" role="alert">
            <CircleAlert size={18} class="danger-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{problemText(work.problem.code, t)}</strong>
              <RawError detail={work.problem.detail} label={t.rawDetails} />
            </div>
          </div>
        {/if}

        <!-- Consistent left-column commit anchor -->
        {#if recovery.kind !== 'none'}
          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-primary" onclick={runRecovery}>
              {#if recovery.kind === 'resume'}<Play size={17} aria-hidden="true" />{/if}
              {recovery.label}
            </button>
            {#if recovery.kind === 'resume-other'}
              <button type="button" class="btn btn-secondary" onclick={() => void flow.resume()}>{t.ctaCheckNow}</button>
            {/if}
            {#if work.job.status !== 'stopped'}
              <button type="button" class="btn btn-danger-ghost" onclick={() => onRequestCancel ? onRequestCancel() : void flow.cancel()}>
                {t.ctaStop}
              </button>
            {/if}
          </div>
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
            <MonitorCheck size={16} aria-hidden="true" />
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

        <!-- 7-stage spine with each stage's own count -->
        <ol class="milestone-list" aria-label={t.stepWork}>
          {#each work.stages as stage (stage.id)}
            {@const isWarn = stage.state === 'doing' && recovery.kind !== 'none'}
            <li class={['milestone-row', { 'is-done': stage.state === 'done', 'is-active': stage.state === 'doing' && !isWarn, 'is-warn': isWarn }]}>
              <span class="milestone-icon" aria-hidden="true">
                {#if stage.state === 'done'}
                  <Check size={15} class="ok-text" strokeWidth={2.2} />
                {:else if stage.state === 'doing'}
                  <span class={['milestone-dot-active', { 'is-warn': isWarn }]}></span>
                {:else}
                  <span class="milestone-dot-idle"></span>
                {/if}
              </span>
              <span>{work.job.pack.map && stage.id === 'place' ? t.stage_place_map : stageLabel(stage.id, t)}</span>
              <span class="milestone-count">{stageCount(stage)}</span>
            </li>
          {/each}
        </ol>
      </section>

      <!-- Right column: Living Workshop live stream (non-clickable lines) + alternative AIs when waiting/needed -->
      <section class="split-right">
        {#if recovery.kind !== 'none' && work.others.length > 0}
          <div class="plate plate-pad alt-ai-panel">
            <h2 class="alt-heading">{t.otherAisTitle}</h2>
            <div class="choice-stack">
              {#each work.others as { ai, cost, minutes } (ai.provider)}
                {@const about = formatOfferPrice(cost, locale, t)}
                <div class="alt-ai-row">
                  <div class="choice-text">
                    <span class="choice-title">{aiDisplayName(ai.provider, t, providerName)}</span>
                    <span class="choice-sub">
                      {cost.payer.kind === 'key' || cost.payer.kind === 'organization'
                        ? `${about.primary} · ${formatCapLine(cost, t)}` : aiBillingNote(ai, t)}{minutes ? ` · ${formatOfferTime(minutes, locale, t)}` : ''}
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
              {#if work.crew.translate > 0}<span class="crew-badge"><i class="crew-dot t1"></i>{fmt(t.crewActive, { n: work.crew.translate })}</span>{/if}
              {#if work.crew.review > 0}<span class="crew-badge"><i class="crew-dot t2"></i>{fmt(t.crewReview, { n: work.crew.review })}</span>{/if}
              {#if work.crew.terms > 0}<span class="crew-badge"><i class="crew-dot t3"></i>{fmt(t.crewTerms, { n: work.crew.terms })}</span>{/if}
              {#if work.crew.redo > 0}<span class="crew-badge"><i class="crew-dot t4"></i>{fmt(t.crewRedo, { n: work.crew.redo })}</span>{/if}
              {#if work.crew.translate + work.crew.review + work.crew.terms + work.crew.redo === 0}
                <span class="crew-badge">
                  {#if work.starting}<LoaderCircle size={13} class="spin" aria-hidden="true" />{/if}
                  {work.job.pack.name}
                </span>
              {/if}
            </div>

            <div class="seg-tabs" role="tablist">
              <button type="button" role="tab" aria-selected={streamTab === 'all'} class={['seg-tab', { 'is-active': streamTab === 'all' }]}
                onclick={() => (streamTab = 'all')}>
                {t.tabLiveLines}
              </button>
              <button type="button" role="tab" aria-selected={streamTab === 'fixes'} class={['seg-tab', { 'is-active': streamTab === 'fixes' }]}
                onclick={() => (streamTab = 'fixes')}>
                <span>{t.tabLiveFixes}</span>{#if work.fixes > 0}<span class="tab-n">{num.format(work.fixes)}</span>{/if}
              </button>
            </div>
          </div>

          {#if work.files.length > 0}
            <div class="active-lanes-strip">
              {#each work.files.slice(0, 4) as file (file.path)}
                <span class="lane-pill" title={file.path}>
                  <span class="lane-file">{laneName(file.path, locale)}</span>
                  <span>{num.format(file.done)} / {num.format(file.total)}</span>
                </span>
              {/each}
            </div>
          {/if}

          <!-- Non-clickable live proof stream; Inspect opens the full workbench/log -->
          <div class="stream-list" aria-live="polite">
            {#if shownLines.length === 0}
              <div class="stream-empty">{streamTab === 'fixes' ? t.liveFixesEmpty : t.liveEmpty}</div>
            {:else}
              {#each shownLines as line (line.id)}
                <div class={['stream-item', { 'is-fix': line.kind === 'fix' }]}>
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
                    {#if line.reason}<div class="stream-reason">{line.reason}</div>{/if}
                  {:else}
                    <div class="stream-dst">{line.text}</div>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>
        </div>
      </section>
    </div>
  </main>
{/if}

<style>
  .split-left.is-recovery { gap: 14px; }
  .head-stack { display: flex; flex-direction: column; gap: 6px; }
  .percent-row { display: flex; align-items: center; flex-wrap: wrap; gap: 10px 14px; }
  .compact-emblem { width: 46px; height: 46px; border-radius: 12px; }
  .sub-copy { margin: 0; font-size: var(--fs-base); color: var(--fg-2); line-height: var(--leading-body); }
  .progress-stack { display: flex; flex-direction: column; gap: 8px; }
  .notice-box :global(.info-ic) { color: var(--info); flex: none; margin-top: 2px; }
  .cost-callout { display: flex; align-items: baseline; justify-content: space-between; gap: 12px; }
  .cost-callout strong { font-size: var(--fs-xl); font-variant-numeric: tabular-nums; }
  .reassure-bar {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    padding: 10px 14px;
    border-radius: var(--radius-card);
    background: var(--surface);
    border: 1px solid var(--line-soft);
    font-size: var(--fs-sm);
    color: var(--fg-2);
    width: fit-content;
    max-width: 100%;
  }
  .reassure-bar :global(svg) { color: var(--sage); flex: none; }
  .auto-resume-row { overflow: hidden; }

  .milestone-list { display: flex; flex-direction: column; gap: 2px; margin: 4px 0 0; padding: 0; list-style: none; }
  .milestone-row { display: grid; grid-template-columns: 20px minmax(0, 1fr) auto; align-items: center; gap: 10px; padding: 6px 0; font-size: var(--fs-sm); color: var(--fg-subtle); }
  .milestone-row.is-done { color: var(--fg-muted); }
  .milestone-row.is-active { color: var(--fg); font-weight: 650; }
  .milestone-row.is-warn { color: var(--warn); font-weight: 650; }
  .milestone-icon { width: 18px; height: 18px; display: grid; place-items: center; }
  .milestone-dot-active { width: 8px; height: 8px; border-radius: var(--radius-full); background: var(--sage); }
  .milestone-dot-active.is-warn { background: var(--warn); }
  .milestone-dot-idle { width: 6px; height: 6px; border-radius: var(--radius-full); background: var(--line-strong); }
  .milestone-count { font-size: var(--fs-xs); font-variant-numeric: tabular-nums; color: var(--fg-muted); }

  .alt-ai-panel { display: flex; flex-direction: column; gap: 12px; }
  .alt-heading { margin: 0; font-size: var(--fs-sm); font-weight: 650; color: var(--fg-2); }
  .alt-ai-row { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 12px 14px; border-radius: var(--radius-card); background: var(--bg-deep); border: 1px solid var(--line-soft); }

  .workshop-panel { background: var(--surface); border: 1px solid var(--line-soft); border-radius: var(--radius-stage); overflow: hidden; display: flex; flex-direction: column; }
  .workshop-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 12px 16px; border-bottom: 1px solid var(--line-soft); background: var(--bg-deep); }
  .crew-strip { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .crew-badge { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg-2); font-variant-numeric: tabular-nums; }
  .crew-dot { width: 7px; height: 7px; border-radius: var(--radius-full); }
  .crew-dot.t1 { background: var(--tone-1); }
  .crew-dot.t2 { background: var(--tone-2); }
  .crew-dot.t3 { background: var(--tone-3); }
  .crew-dot.t4 { background: var(--tone-4); }

  .seg-tabs { display: inline-flex; background: var(--surface); border: 1px solid var(--line-soft); border-radius: var(--radius-control); padding: 2px; gap: 2px; }
  .seg-tab { display: inline-flex; align-items: center; gap: 6px; min-height: 40px; padding: 0 12px; border-radius: 4px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .tab-n { color: var(--fg-subtle); }
  .seg-tab:hover { color: var(--fg); }
  .seg-tab.is-active { background: var(--surface-2); color: var(--fg); }

  .active-lanes-strip { display: flex; flex-wrap: wrap; gap: 6px; padding: 10px 16px; border-bottom: 1px solid var(--line-soft); }
  .lane-pill { display: inline-flex; align-items: center; gap: 6px; padding: 4px 10px; border-radius: var(--radius-control); background: var(--bg-deep); border: 1px solid var(--line-soft); font-size: var(--fs-xs); color: var(--fg-2); font-variant-numeric: tabular-nums; max-width: 100%; }
  .lane-file { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 18ch; }

  .stream-list { display: flex; flex-direction: column; }
  .stream-empty { padding: 32px 20px; text-align: center; font-size: var(--fs-sm); color: var(--fg-muted); }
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

  @media (max-width: 960px) {
    .milestone-row { padding: 4px 0; }
    .stream-item { padding: 9px 14px; gap: 3px; }
  }
  @media (max-height: 640px) {
    .stream-list .stream-item:nth-child(n+4) { display: none; }
    .active-lanes-strip { padding: 8px 14px; }
  }
</style>
