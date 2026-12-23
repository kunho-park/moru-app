<script lang="ts">
  import { Download, FileText, GitFork, MessageCircle } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow } from './flow';
  import { fixCategoryLabel, flowCopy, fmt, stageLabel } from './flowCopy';
  import type { Locale } from './ipc';
  import { laneActivity, laneName } from './laneFiles.svelte';
  import RunPanel from './RunPanel.svelte';
  import { settingsCopy } from './settingsCopy';
  import type { WorkbenchState } from './state.svelte';
  import Stepper from './Stepper.svelte';
  import TermDesk from './TermDesk.svelte';
  import { TermRecord } from './termRecord.svelte';
  import { limits } from './translationDefaults';

  export type LogEntry = { id: number; time: string; kind: 'stage' | 'batch' | 'warn'; tag: string; message: string; detail?: string };

  let {
    flow,
    wb,
    locale,
    initialTab = 'lanes',
    sampleLogs = [],
    onToast,
  }: {
    flow: Flow;
    wb: WorkbenchState;
    locale: Locale;
    initialTab?: 'lanes' | 'log' | 'terms';
    sampleLogs?: LogEntry[];
    onToast?: (msg: string) => void;
  } = $props();

  let tab = $state<'lanes' | 'log' | 'terms'>(untrack(() => initialTab));
  let logFilter = $state<'all' | 'stage' | 'batch' | 'warn'>('all');
  let f = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let sc = $derived(settingsCopy[locale]);
  let num = $derived(new Intl.NumberFormat(locale));
  let work = $derived(flow.work);
  let activity = $derived(laneActivity(wb.run?.workers.rows));
  let terms = $derived(new TermRecord(wb.client, wb.jobId, wb.run));

  $effect(() => {
    const rec = terms;
    if (wb.jobId) untrack(() => void rec.load());
  });

  // Derive structured log rows from wb.run.log when live, else fall back to provided sample logs.
  let liveLogs = $derived.by((): LogEntry[] => {
    if (!wb.run?.log.length) return sampleLogs;
    return wb.run.log.slice(-200).reverse().map(({ sequence, time, message }) => {
      const ts = wb.time(time);
      if (message.event === 'preparing' || message.event === 'plan' || message.event === 'job') {
        return { id: sequence, time: ts, kind: 'stage', tag: f.logFilterStage, message: message.event === 'preparing' ? message.phase : base[message.event] };
      }
      if (message.event === 'entry_failed' || message.event === 'paused') {
        return { id: sequence, time: ts, kind: 'warn', tag: f.logFilterWarn, message: message.event === 'entry_failed' ? `${message.key} · ${message.file}` : message.reason === 'user' ? base.paused : base[message.reason] };
      }
      return {
        id: sequence,
        time: ts,
        kind: 'batch',
        tag: f.logFilterBatch,
        message: message.event === 'progress'
          ? `${laneName(message.file, locale)} (${num.format(message.done)} / ${num.format(message.total)})`
          : message.event === 'batch_started'
            ? `#${message.request_id} · ${laneName(message.file, locale)}`
            : message.event === 'named' ? `${message.source} → ${message.target}` : base[message.event] ?? message.event,
      };
    });
  });

  let shownLogs = $derived(logFilter === 'all' ? liveLogs : liveLogs.filter((row) => row.kind === logFilter));

  function saveLog() {
    if (wb.job) { void wb.saveJobLog(wb.job); return; }
    onToast?.(base.saved);
  }
</script>

<section class="detail-shell stage-enter" aria-label={f.ctaInspect}>
  <header class="detail-head">
    <div class="detail-title">
      <h1 class="hero-title-sm name-original">{work?.job.pack.name ?? wb.folderName ?? base.thisJob}</h1>
      {#if work?.at}
        <span class="pill pill-cream">{stageLabel(work.at, f)}</span>
      {/if}
    </div>

    <div class="chip-row" role="tablist">
      <button type="button" role="tab" aria-selected={tab === 'lanes'} class={['chip-btn', { 'is-active': tab === 'lanes' }]}
        onclick={() => (tab = 'lanes')}>
        <GitFork size={15} aria-hidden="true" />{f.detailTabLanes}
      </button>
      <button type="button" role="tab" aria-selected={tab === 'log'} class={['chip-btn', { 'is-active': tab === 'log' }]}
        onclick={() => (tab = 'log')}>
        <FileText size={15} aria-hidden="true" />{f.detailTabLog}
      </button>
      {#if wb.jobId}
        <button type="button" role="tab" aria-selected={tab === 'terms'} class={['chip-btn', { 'is-active': tab === 'terms' }]}
          onclick={() => (tab = 'terms')}>
          <MessageCircle size={15} aria-hidden="true" />{f.detailTabTerms}
        </button>
      {/if}
    </div>
  </header>

  {#if tab === 'lanes'}
    {#if wb.run}
      <div class="plate">
        <RunPanel {wb} {activity} />
      </div>
    {:else if work}
      <div class="detail-grid">
        <section class="plate plate-pad lane-panel">
          <div class="panel-top">
            <h2 class="section-title">{f.detailTabLanes} ({num.format(work.files.length)})</h2>
            <div class="ceiling-ctrl">
              <span class="fact-line">{sc.concurrency}</span>
              <Stepper value={work.atOnce} min={limits.max_concurrent[0]} max={limits.max_concurrent[1]}
                label={sc.concurrency} less={sc.decrease} more={sc.increase}
                onchange={(next) => void flow.setAtOnce(next)} />
            </div>
          </div>

          <div class="lane-list">
            {#each work.files as file (file.path)}
              {@const pct = file.total > 0 ? Math.min(100, Math.round((file.done / file.total) * 100)) : 0}
              <div class="lane-row">
                <div class="lane-top">
                  <strong title={file.path}>{laneName(file.path, locale)}</strong>
                  <span class="fact-line">{num.format(file.done)} / {num.format(file.total)}</span>
                </div>
                <span class="path-tail mono subtle">{file.path}</span>
                <div class="progress-track small"><div class="progress-fill" style:width={`${pct}%`}></div></div>
              </div>
            {/each}
          </div>
        </section>

        <section class="plate plate-pad lane-panel">
          <h2 class="section-title">{f.tabLiveLines}</h2>
          <div class="feed-list">
            {#each work.live.slice(0, 40) as line (line.id)}
              <div class={['feed-row', { 'is-fix': line.kind === 'fix' }]}>
                <div class="lane-top">
                  <span class="fact-line">{laneName(line.file, locale)} · <span class="mono">{line.key}</span></span>
                  {#if line.kind === 'fix'}<span class="pill pill-sage">{fixCategoryLabel(line.category, f)}</span>{/if}
                </div>
                <div class="feed-src">{line.source}</div>
                <div class="feed-dst">{line.text}</div>
              </div>
            {/each}
          </div>
        </section>
      </div>
    {/if}

  {:else if tab === 'log'}
    <div class="log-bar">
      <div class="chip-row" role="group" aria-label={f.detailTabLog}>
        {#each (['all', 'stage', 'batch', 'warn'] as const) as kind (kind)}
          <button type="button" class={['chip-btn', { 'is-active': logFilter === kind }]} onclick={() => (logFilter = kind)}>
            {kind === 'all' ? f.logFilterAll : kind === 'stage' ? f.logFilterStage : kind === 'batch' ? f.logFilterBatch : f.logFilterWarn}
          </button>
        {/each}
      </div>
      <button type="button" class="btn btn-sm btn-secondary" onclick={saveLog}>
        <Download size={15} aria-hidden="true" />{f.logSave}
      </button>
    </div>

    <div class="log-list" role="log" aria-label={f.detailTabLog}>
      {#if shownLogs.length === 0}
        <p class="empty-log">{base.noEvents}</p>
      {:else}
        {#each shownLogs as entry (entry.id)}
          <div class={['log-row', { 'is-warn': entry.kind === 'warn' }]}>
            <span class="log-time mono">{entry.time}</span>
            <span class={['pill', entry.kind === 'warn' ? 'pill-warn' : entry.kind === 'stage' ? 'pill-sage' : '']}>{entry.tag}</span>
            <span class="log-msg">{entry.message}</span>
            {#if entry.detail}<span class="subtle mono">{entry.detail}</span>{/if}
          </div>
        {/each}
      {/if}
    </div>

  {:else}
    <div class="plate">
      <TermDesk {wb} record={terms} />
    </div>
  {/if}
</section>

<style>
  .detail-shell { display: flex; flex-direction: column; gap: 16px; width: 100%; }
  .detail-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }
  .detail-title { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; min-width: 0; }
  .detail-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; align-items: start; }
  .lane-panel { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  .panel-top { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
  .ceiling-ctrl { display: inline-flex; align-items: center; gap: 10px; }
  .lane-list, .feed-list { display: flex; flex-direction: column; gap: 12px; }
  .lane-row, .feed-row { display: flex; flex-direction: column; gap: 5px; padding: 12px 14px; border: 1px solid var(--line-soft); border-radius: var(--radius-card); background: var(--bg-deep); }
  .feed-row.is-fix { background: var(--sage-soft); }
  .lane-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .lane-top strong { font-size: var(--fs-sm); color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .progress-track.small { height: 6px; }
  .feed-src { font-family: var(--font-en); font-size: var(--fs-xs); color: var(--fg-muted); overflow-wrap: anywhere; }
  .feed-dst { font-size: var(--fs-sm); color: var(--fg); overflow-wrap: anywhere; }

  .log-bar { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; }
  .log-list {
    font-size: var(--fs-xs);
    background: var(--surface);
    border: 1px solid var(--line-soft);
    border-radius: var(--radius-stage);
    overflow: hidden;
  }
  .log-row {
    display: grid;
    grid-template-columns: 76px auto minmax(0, 1fr) auto;
    gap: 10px;
    padding: 10px 14px;
    border-top: 1px solid var(--line-soft);
    align-items: center;
  }
  .log-row:first-child { border-top: none; }
  .log-row.is-warn { background: var(--warn-soft); }
  .log-time { color: var(--fg-subtle); font-variant-numeric: tabular-nums; }
  .log-msg { color: var(--fg); overflow-wrap: anywhere; }
  .empty-log { padding: 28px; text-align: center; color: var(--fg-muted); }

  @media (max-width: 900px) {
    .detail-grid { grid-template-columns: minmax(0, 1fr); }
    .log-row { grid-template-columns: 70px auto minmax(0, 1fr); }
  }
</style>
