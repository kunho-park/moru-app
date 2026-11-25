<script lang="ts">
  import { BookOpen, Check, ChevronLeft, ChevronRight, CircleX, History, Merge, Pencil, RefreshCw, Search, TriangleAlert, Undo2, X } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import type { WorkbenchState } from './state.svelte';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import type { ReviewTool } from './ReviewDesk.svelte';
  import { reviewCopy } from './reviewCopy';
  import { diagnostic, shownText } from './reviewText';
  import ReviewTable from './ReviewTable.svelte';
  import ReviewBatchTools from './ReviewBatchTools.svelte';
  import Notice from './Notice.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  let d = $derived(wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  let t = $derived(reviewCopy(wb.locale));
  const filters = ['failed','warning','edited','all'] as const;
  type Filter = typeof filters[number];
  let mode = $state<ReviewTool | null>(null);
  let history = $state(false);
  let page = $state(0);
  const size = 40;
  let pages = $derived(Math.max(1, Math.ceil((d?.filtered.length ?? 0) / size)));
  let current = $derived(Math.min(page,pages - 1));
  let visible = $derived(d?.filtered.slice(current * size,(current + 1) * size) ?? []);
  let picked = $derived.by(() => {
    let failed = 0, warning = 0, approvable = false;
    if (d) for (const r of d.selection.values()) {
      if (r.status === 'failed') failed++; else if (r.status === 'warning') warning++;
      if (r.translated_text !== null) approvable = true;
    }
    return {failed, warning, approvable};
  });
  $effect(() => { const desk = d; if (desk) untrack(() => { void desk.ensureLoaded(); }); });
  /** Open a row's editor from the result list above the table, on the page that holds it. */
  function edit(row: ReviewRow) {
    if (!d) return;
    const key = rowKey(row.id);
    // A filter or search can hide it; drop them rather than the edit.
    if (!d.filtered.some(r => rowKey(r.id) === key)) { d.query = ''; d.filters.clear(); }
    const index = d.filtered.findIndex(r => rowKey(r.id) === key);
    if (index >= 0) page = Math.floor(index / size);
    d.edit(row);
  }
  function close() { d?.clearDraft(); mode = null; }
  function toggle(next: NonNullable<typeof mode>) { d?.clearDraft(); mode = mode === next ? null : next; }
  function filter(key: Filter) {
    if (!d) return;
    if (key === 'all') d.filters.clear(); else if (d.filters.has(key)) d.filters.delete(key); else d.filters.add(key);
    d.selection.clear(); page = 0; close();
  }
  function approve() {
    const desk = d;
    if (!desk) return;
    const edits = [...desk.selection.values()].flatMap(r => { const text = shownText(r); return text === null ? [] : [{id:r.id,text}]; });
    if (!edits.length) return;
    close();
    void desk.run('preview', async () => desk.stage(await desk.client.call('review_edit',{id:desk.id,edits})));
  }
  function shortcut(e: KeyboardEvent) {
    if (!d?.loaded || d.busy || wb.dialog || e.defaultPrevented || e.isComposing || e.repeat || (!e.ctrlKey && !e.metaKey) || e.altKey || e.shiftKey) return;
    const el = e.target instanceof HTMLElement ? e.target : null;
    if (el?.closest('textarea,select,input:not([type=checkbox]),[contenteditable=true],[role=dialog]')) return;
    if (!el?.closest('.review-desk,[data-review-proposals]') && el !== document.body) return;
    if (e.key.toLowerCase() === 'z' && d.lastBatch) { e.preventDefault(); close(); void d.undo(d.lastBatch.id); }
    if (e.key.toLowerCase() === 'a' && el?.closest('.review-desk')) {
      e.preventDefault(); for (const r of d.filtered) d.select(r,true); d.clearDraft();
    }
  }
</script>
<svelte:window onkeydown={shortcut} />
{#if d}
  <section class="review-desk" aria-label={wb.text.review} aria-busy={!!d.busy}>
    <div class="filters">
      {#each filters as key (key)}
        <button class="chip" aria-pressed={key === 'all' ? !d.filters.size : d.filters.has(key)} disabled={!d.loaded || !!d.busy} onclick={() => filter(key)}>
          {#if key === 'failed'}<CircleX size={13} />{:else if key === 'warning'}<TriangleAlert size={13} />{:else if key === 'edited'}<Pencil size={13} />{/if}
          {key === 'edited' ? t.edited : wb.text[key]} <span>{d.loaded ? wb.number(d.counts[key]) : '—'}</span>
        </button>
      {/each}
      <label class="search"><Search size={14} /><input type="search" aria-label={wb.text.reviewSearch} placeholder={wb.text.reviewSearch} bind:value={d.query} disabled={!!d.busy} oninput={() => { page=0; close(); }} /></label>
    </div>
    {#if d.problem}<Notice text={wb.text} notice={{title:'error', cause:diagnostic(d.problem, t) ?? undefined, detail:d.problem}} dismiss={() => { if (d) d.problem=null; }} />{/if}
    {#if d.loaded}
      <div class={['bulk', { active: d.selection.size > 0 }]} role="toolbar" aria-label={wb.text.selected}>
        {#if d.selection.size}<b><Check size={14} />{wb.number(d.selection.size)} {t.rows}</b>{/if}
        <button class="control" aria-pressed={mode === 'replace'} disabled={!!d.busy || !d.rows.length} onclick={() => toggle('replace')}><Search size={13} />{wb.text.replace}</button>
        <button class="control" aria-pressed={mode === 'term'} disabled={!!d.busy || !d.rows.length} onclick={() => toggle('term')}><BookOpen size={13} />{t.terms}</button>
        <button class="control" aria-pressed={mode === 'unify'} disabled={!!d.busy || !d.rows.length} onclick={() => toggle('unify')}><Merge size={13} />{t.unify}{#if d.names.length}<span class="badge">{wb.number(d.names.length)}</span>{/if}</button>
        {#if d.selection.size}
          <button class="control" aria-pressed={mode === 'retranslate'} disabled={!!d.busy || job.is_mock} onclick={() => toggle('retranslate')}><RefreshCw size={13} />{wb.text.retranslate}…</button>
          <button class="control" disabled={!!d.busy || !picked.approvable} onclick={approve}><Check size={13} />{wb.text.approve}</button>
          {#if d.lastBatch}<button class="control quiet" disabled={!!d.busy} onclick={() => { if (d?.lastBatch) { close(); void d.undo(d.lastBatch.id); } }}>{wb.text.undo}</button>{/if}
          <button class="icon-control quiet end" title={wb.text.clear} aria-label={wb.text.clear} disabled={!!d.busy} onclick={() => { d?.selection.clear(); close(); }}><X size={14} /></button>
        {:else}
          <button class="icon-control quiet end" title={wb.text.refresh} aria-label={wb.text.refresh} disabled={!!d.busy} onclick={() => { close(); void d?.reload(); }}><RefreshCw size={14} /></button>
        {/if}
      </div>
      {#if d.busy && d.busy !== 'ai' && d.busy !== 'retranslate'}<p class="status" role="status">{d.busy === 'load' ? wb.text.reviewBusy : wb.text.workingChanges}</p>{/if}
      <div class="tools-scroll pane-scroll">
        {#key mode}<ReviewBatchTools {wb} {d} {job} {mode} {close} {edit} />{/key}
        {#if history}<section class="history">
          <h3>{wb.text.history}</h3>
          {#if d.batches.length}{#each d.batches.toReversed() as b (b.id)}<div><span>#{wb.number(b.id)} · {wb.number(b.rows)} {t.rows}</span>{#if b.undone}<span>{wb.text.undone}</span>{:else}<button class="control quiet" disabled={!!d.busy} onclick={() => { close(); void d?.undo(b.id); }}>{wb.text.undo}</button>{/if}</div>{/each}{:else}<p>{wb.text.noBatches}</p>{/if}
        </section>{/if}
      </div>
      <div class="table-scroll pane-scroll">
        {#if visible.length}<ReviewTable {wb} {d} {job} rows={visible} />{:else}<p class="status">{wb.text.reviewEmpty}</p>{/if}
      </div>
    {:else}
      <div class="status">{#if d.busy}<span role="status">{wb.text.reviewBusy}</span>{:else}<button class="control" onclick={() => d?.reload()}><RefreshCw size={14} />{wb.text.refresh}</button>{/if}</div>
    {/if}
    <footer>
      <span>{wb.text.selected} {wb.number(d.selection.size)} · {wb.text.failed} {wb.number(picked.failed)} · {wb.text.warning} {wb.number(picked.warning)}</span>
      {#if d.receipt}<span role="status">{d.receipt.undone ? wb.text.undone : wb.text.saved} · {wb.number(d.receipt.rows)} {t.rows}</span>{/if}
      {#if d.lastBatch}<button class="foot-button" disabled={!!d.busy} title={`${t.recent} #${d.lastBatch.id}`} onclick={() => { if (d?.lastBatch) { close(); void d.undo(d.lastBatch.id); } }}><Undo2 size={13} />{wb.text.undo} <kbd>Ctrl+Z</kbd></button>{/if}
      <button class="foot-button" aria-label={wb.text.history} title={wb.text.history} aria-expanded={history} onclick={() => history=!history}><History size={14} />{wb.number(d.batches.length)}</button>
      {#if pages > 1}<nav class="pager" aria-label={wb.text.strings}><button aria-label={wb.text.previous} disabled={!current} onclick={() => page=current-1}><ChevronLeft size={14} /></button><span>{wb.number(current + 1)} / {wb.number(pages)}</span><button aria-label={wb.text.next} disabled={current >= pages-1} onclick={() => page=current+1}><ChevronRight size={14} /></button></nav>{:else}<small>{t.shortcuts}</small>{/if}
    </footer>
  </section>
{/if}
<style>
  .review-desk { flex:1; display:flex; flex-direction:column; height:100%; min-height:0; min-width:0; overflow:auto; background:var(--surface); font-size:var(--text-sm); }
  .filters,.bulk,footer { flex:none; display:flex; flex-wrap:wrap; align-items:center; gap:6px; padding:10px 16px; border-bottom:1px solid var(--line); }
  .chip { display:inline-flex; align-items:center; gap:5px; min-height:28px; padding:2px 9px; border-radius:var(--radius-control); border:1px solid var(--line); color:var(--fg-muted); font-size:var(--text-xs); font-weight:550; }
  .chip[aria-pressed='true'] { border-color:var(--cream); color:var(--fg); background:var(--cream-soft); } .chip span { font-variant-numeric:tabular-nums; color:var(--fg-muted); }
  .search { display:flex; align-items:center; gap:6px; flex:1 1 125px; min-width:95px; height:30px; padding:0 8px; border:1px solid var(--line); border-radius:var(--radius-control); background:var(--bg-deep); color:var(--fg-muted); }
  .search input { min-width:0; width:100%; background:transparent; color:var(--fg); font-size:var(--text-xs); } footer { color:var(--fg-muted); font-size:var(--text-xs); }
  .bulk { padding-block:8px; } .bulk.active { background:var(--cream-soft); border-color:var(--cream); } .bulk b,.foot-button,.pager { display:inline-flex; align-items:center; gap:5px; }
  .bulk .control,.bulk .icon-control,.history .control { min-height:27px; padding:3px 7px; font-size:var(--text-xs); } .bulk [aria-pressed='true'] { border-color:var(--cream); } .end { margin-inline-start:auto; }
  .tools-scroll { flex:none; max-height:45%; } .table-scroll { flex:1 1 auto; min-height:64px; }
  footer { margin-top:auto; min-height:42px; padding-block:5px; border-bottom:0; border-top:1px solid var(--line); gap:4px 12px; background:var(--surface); } .foot-button,.pager button { min-height:26px; } kbd { padding:0 3px; border:1px solid var(--line); border-radius:var(--radius-control); }
  footer small,.pager { margin-inline-start:auto; } .pager button { display:grid; place-items:center; width:24px; } button:disabled { opacity:.65; }
  .status,.history { padding:8px 16px; color:var(--fg-muted); font-size:var(--text-xs); } .history { border-bottom:1px solid var(--line); } .history h3 { color:var(--fg); font-weight:600; } .history > div { display:flex; align-items:center; justify-content:space-between; border-bottom:1px solid var(--line-soft); }
  @media(max-width:950px) { .filters,.bulk,footer { padding-inline:9px; gap:4px; } .chip { padding-inline:5px; } footer small { display:none; } .tools-scroll { max-height:40%; } }
</style>
