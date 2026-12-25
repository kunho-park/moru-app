<script lang="ts">
  import { Check, ChevronLeft, ChevronRight, Search, Trash2, X } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow, JobCard } from './flow';
  import { flowCopy, fmt, jobLabel } from './flowCopy';
  import { formatRelativeTime } from './flowView';
  import type { Locale } from './ipc';
  import PackAvatar from './PackAvatar.svelte';

  let {
    flow,
    locale,
    onClose,
    onOpenJob,
    onRequestDelete,
  }: {
    flow: Flow;
    locale: Locale;
    onClose: () => void;
    onOpenJob: (id: string) => void;
    onRequestDelete: (job: JobCard) => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let num = $derived(new Intl.NumberFormat(locale));
  let query = $state('');
  let page = $state(0);
  const pageSize = 25;
  const now = Date.now();

  let filtered = $derived.by(() => {
    const q = query.trim().toLocaleLowerCase();
    if (!q) return flow.past;
    return flow.past.filter((job) => job.pack.name.toLocaleLowerCase().includes(q));
  });
  let totalPages = $derived(Math.max(1, Math.ceil(filtered.length / pageSize)));
  let safePage = $derived(Math.min(page, totalPages - 1));
  let visible = $derived(filtered.slice(safePage * pageSize, (safePage + 1) * pageSize));

  function canDelete(job: JobCard): { ok: boolean; reason?: string } {
    if (job.status === 'running' || job.status === 'finishing') return { ok: false, reason: t.deleteBlockedRunning };
    if (job.applied) return { ok: false, reason: t.deleteBlockedApplied };
    return { ok: true };
  }

  function statusTone(job: JobCard): string {
    if (job.status === 'done') return 'pill-sage';
    if (job.status === 'waiting' || job.status === 'needs') return 'pill-warn';
    if (job.status === 'running' || job.status === 'finishing') return 'pill-cream';
    return '';
  }
</script>

<div class="drawer">
  <header class="drawer-head">
    <h2 class="drawer-title">{t.pastWork}</h2>
    <button type="button" class="icon-control quiet" aria-label={base.close} onclick={onClose}>
      <X size={18} />
    </button>
  </header>

  <div class="drawer-body">
    {#if flow.past.length > 4}
      <div class="search-wrap">
        <Search size={16} aria-hidden="true" />
        <input type="search" class="text-input" bind:value={query} oninput={() => (page = 0)}
          placeholder={t.historySearch} aria-label={t.historySearch} />
      </div>
    {/if}

    {#if visible.length === 0}
      <p class="empty-note">{t.historyEmpty}</p>
    {:else}
      <div class="plate-list" role="list">
        {#each visible as job (job.id)}
          {@const del = canDelete(job)}
          {@const active = job.status !== 'queued' && job.status !== 'done'}
          {@const pct = job.progress != null ? Math.round(job.progress * 100) : null}
          <div class="history-row" role="listitem">
            <button type="button" class="history-open" onclick={() => onOpenJob(job.id)}>
              <PackAvatar name={job.pack.name} icon={job.pack.icon} map={job.pack.map} size="sm" />
              <div class="history-info">
                <div class="history-top">
                  <strong class="name-original truncate" title={job.pack.name}>{job.pack.name}</strong>
                  <span class={['pill', statusTone(job)]}>
                    {#if job.status === 'done'}<Check size={12} aria-hidden="true" />{/if}
                    {jobLabel(job, t)}
                  </span>
                </div>
                <div class="fact-line">
                  <span>{formatRelativeTime(job.changedAt, now, t)}</span>
                  {#if job.pack.map && job.way}
                    <span class="fact-dot" aria-hidden="true"></span>
                    <span>{job.way === 'pack' ? t.wayPackTitle : t.wayCopyTitle}</span>
                  {/if}
                  {#if job.applied}
                    <span class="fact-dot" aria-hidden="true"></span>
                    <span class="ok-text">{t.stateApplied}</span>
                  {/if}
                  {#if job.left > 0}
                    <span class="fact-dot" aria-hidden="true"></span>
                    <span class="warning-text">{t.statLeft} {num.format(job.left)}</span>
                  {/if}
                </div>
                {#if active && pct !== null}
                  <div class="mini-bar"><div class="mini-fill" style:width={`${pct}%`}></div></div>
                {/if}
              </div>
            </button>

            <button
              type="button"
              class="icon-control quiet del-btn"
              aria-label={`${base.deleteJob}: ${job.pack.name}`}
              title={del.ok ? base.deleteJob : del.reason}
              disabled={!del.ok}
              onclick={() => onRequestDelete(job)}
            >
              <Trash2 size={16} aria-hidden="true" />
            </button>
          </div>
        {/each}
      </div>

      {#if totalPages > 1}
        <nav class="pager" aria-label={t.pastWork}>
          <span class="fact-line">
            {fmt(t.pageInfo, {
              from: num.format(safePage * pageSize + 1),
              to: num.format(Math.min(filtered.length, (safePage + 1) * pageSize)),
              total: num.format(filtered.length),
            })}
          </span>
          <div class="action-bar">
            <button type="button" class="btn btn-sm btn-secondary" aria-label={base.previous} disabled={safePage === 0} onclick={() => (page = safePage - 1)}>
              <ChevronLeft size={15} />
            </button>
            <button type="button" class="btn btn-sm btn-secondary" aria-label={base.next} disabled={safePage >= totalPages - 1} onclick={() => (page = safePage + 1)}>
              <ChevronRight size={15} />
            </button>
          </div>
        </nav>
      {/if}
    {/if}
  </div>
</div>

<style>
  .search-wrap { position: relative; display: flex; align-items: center; }
  .search-wrap :global(svg) { position: absolute; inset-inline-start: 14px; color: var(--fg-subtle); pointer-events: none; }
  .search-wrap .text-input { padding-inline-start: 40px; }
  .empty-note { margin: 20px 0; text-align: center; color: var(--fg-muted); font-size: var(--fs-sm); }

  .history-row { display: flex; align-items: center; gap: 6px; padding-inline-end: 8px; }
  .history-row:hover { background: var(--surface-2); }
  .history-open { flex: 1; min-width: 0; display: flex; align-items: flex-start; gap: 12px; padding: 12px 14px; min-height: 60px; }
  .history-info { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 5px; }
  .history-top { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .history-top strong { font-size: var(--fs-sm); color: var(--fg); min-width: 0; }
  .mini-bar { width: 100%; height: 4px; border-radius: var(--radius-full); background: var(--bg-deep); overflow: hidden; margin-top: 2px; }
  .mini-fill { height: 100%; background: var(--sage); border-radius: var(--radius-full); }
  .del-btn { color: var(--fg-muted); }
  .del-btn:hover:not(:disabled) { color: var(--danger); background: var(--danger-soft); }
  .pager { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
</style>
