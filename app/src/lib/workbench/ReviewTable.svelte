<script lang="ts">
  import { Check, ChevronDown, ChevronRight, CircleX, MapPin, Pencil, RefreshCw, TriangleAlert } from '@lucide/svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { flowCopy } from './flowCopy';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { mapList, sceneName } from './mapCopy';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import RetranslatePrice from './RetranslatePrice.svelte';
  import ReviewIssues from './ReviewIssues.svelte';
  import { reviewCopy } from './reviewCopy';
  import { placeholderParts, shownText } from './reviewText';
  import type { WorkbenchState } from './state.svelte';

  let {
    wb,
    d,
    job,
    rows,
    allRows = d.rows,
    focusedKey = null,
    mapMode = false,
    onFocusRow,
  }: {
    wb: WorkbenchState;
    d: ReviewDesk;
    job: Job;
    rows: ReviewRow[];
    allRows?: ReviewRow[];
    focusedKey?: string | null;
    mapMode?: boolean;
    onFocusRow?: (index: number) => void;
  } = $props();

  let t = $derived(reviewCopy(wb.locale));
  let f = $derived(flowCopy(wb.locale));
  let closed = new SvelteSet<string>();
  let anchor = $state('');

  /** A map's rows go by the scene they show in. */
  function groupOf(row: ReviewRow): string {
    const scene = mapMode ? d.sceneAt(row) : undefined;
    return scene === undefined ? row.id.file : `scene ${scene}`;
  }
  let editing = $derived(d.editing ? d.byKey.get(d.editing) : undefined);
  const shut = (group: string) => closed.has(group) && !(editing && groupOf(editing) === group);

  let groups = $derived.by(() => {
    const m = new Map<string, { row: ReviewRow; pageIdx: number }[]>();
    rows.forEach((row, pageIdx) => {
      const group = groupOf(row);
      const g = m.get(group);
      if (g) g.push({ row, pageIdx });
      else m.set(group, [{ row, pageIdx }]);
    });
    return m;
  });

  // Index by file so opening any row instantly finds its immediate previous and next neighbour lines.
  let fileIndex = $derived.by(() => {
    const byFile = new Map<string, ReviewRow[]>();
    for (const r of allRows) {
      const list = byFile.get(r.id.file);
      if (list) list.push(r);
      else byFile.set(r.id.file, [r]);
    }
    return byFile;
  });

  let fileStats = $derived.by(() => {
    const counts = new Map<string, { failed: number; warning: number }>();
    for (const r of d.rows) {
      if (r.status === 'failed' || r.status === 'warning') {
        let n = counts.get(r.id.file);
        if (!n) { n = { failed: 0, warning: 0 }; counts.set(r.id.file, n); }
        n[r.status]++;
      }
    }
    return counts;
  });

  let visible = $derived(rows.filter((r) => !shut(groupOf(r))));
  let pageSelected = $derived(visible.length > 0 && visible.every((r) => d.selection.has(rowKey(r.id))));

  function neighbours(row: ReviewRow): { prev: ReviewRow | null; next: ReviewRow | null } {
    const list = fileIndex.get(row.id.file);
    if (!list) return { prev: null, next: null };
    const k = rowKey(row.id);
    const idx = list.findIndex((item) => rowKey(item.id) === k);
    if (idx < 0) return { prev: null, next: null };
    return { prev: list[idx - 1] ?? null, next: list[idx + 1] ?? null };
  }

  function select(row: ReviewRow, checked: boolean, range: boolean) {
    const key = rowKey(row.id);
    if (range && anchor) {
      const start = d.filtered.findIndex((r) => rowKey(r.id) === anchor);
      const end = d.filtered.indexOf(row);
      if (start >= 0 && end >= 0) {
        for (let i = Math.min(start, end); i <= Math.max(start, end); i++) d.select(d.filtered[i]!, checked);
      } else d.select(row, checked);
    } else d.select(row, checked);
    anchor = key;
    d.clearDraft();
  }

  function reveal(field: HTMLTextAreaElement) {
    field.focus({ preventScroll: true });
    // Opened from a list beside the table, it can be far away.
    field.closest('.review-open-editor')?.scrollIntoView({ block: 'nearest' });
  }

  function prepare(r: ReviewRow) {
    void d.run('preview', async () => {
      d.add(await d.client.call('review_edit', { id: d.id, edits: [{ id: r.id, text: d.editText }] }));
      d.editing = null;
    });
  }
</script>

<div class="review-list">
  <div class="list-head">
    <label class="head-check">
      <input
        type="checkbox"
        aria-label={wb.text.selectShown}
        checked={pageSelected}
        indeterminate={!pageSelected && visible.some((r) => d.selection.has(rowKey(r.id)))}
        disabled={!!d.busy || !visible.length}
        onchange={(e) => { for (const r of visible) d.select(r, e.currentTarget.checked); d.clearDraft(); }}
      />
    </label>
    <span>{wb.text.source} · {job.source}</span>
    <span>{wb.text.target} · {job.target}</span>
    <span class="sr-only">{wb.text.edit}</span>
  </div>

  {#each groups as [group, items] (group)}
    {@const file = items[0]!.row.id.file}
    {@const scene = group === file ? undefined : d.scenes[d.sceneAt(items[0]!.row)!]}
    {@const info = scene ? undefined : fileStats.get(file)}
    {@const mapScene = (scene && sceneName(scene, wb.locale)) ?? mapList(file, wb.locale)}
    {@const title = mapScene ?? d.places.get(file)?.name ?? laneName(file, wb.locale)}
    <div class="file-group">
      <button type="button" class="review-group-head" aria-expanded={!shut(group)}
        onclick={() => shut(group) ? closed.delete(group) : closed.add(group)}>
        <span class="group-left">
          {#if shut(group)}<ChevronRight size={15} aria-hidden="true" />{:else}<ChevronDown size={15} aria-hidden="true" />{/if}
          {#if mapMode || mapScene}<MapPin size={14} class="cream-ic" aria-hidden="true" />{/if}
          <strong>{title}</strong>
          <code class="group-path" title={file}>{file}</code>
        </span>
        <span class="group-stats">
          {#if info?.failed}<span class="danger-text">{wb.text.failed} {wb.number(info.failed)}</span>{/if}
          {#if info?.warning}<span class="warning-text">{wb.text.warning} {wb.number(info.warning)}</span>{/if}
        </span>
      </button>

      {#if !shut(group)}
        {#each items as { row: r, pageIdx } (rowKey(r.id))}
          {@const key = rowKey(r.id)}
          {@const isOpen = d.editing === key}
          {@const isFocused = focusedKey === key}
          {@const adj = isOpen ? neighbours(r) : null}
          <div class={['review-item', { 'is-picked': d.selection.has(key), 'is-open': isOpen || isFocused }]}>
            <div class="check-col">
              <input
                type="checkbox"
                aria-label={`${wb.text.selected} · ${r.id.key}`}
                disabled={!!d.busy}
                checked={d.selection.has(key)}
                onclick={(e) => select(r, e.currentTarget.checked, e.shiftKey)}
              />
              <span class="st-icon" title={wb.text[r.status]}>
                {#if r.status === 'failed'}<CircleX size={15} class="danger-text" aria-hidden="true" />
                {:else if r.status === 'warning'}<TriangleAlert size={15} class="warning-text" aria-hidden="true" />
                {:else if r.reviewed}<Check size={15} class="ok-text" aria-hidden="true" />{/if}
              </span>
            </div>

            <button
              type="button"
              class="row-content-btn"
              onclick={() => { onFocusRow?.(pageIdx); if (!isOpen) d.edit(r); }}
            >
              <span class="src-col">
                <code class="row-key" title={r.id.key}>{r.id.key}</code>
                <span class="row-text" lang={job.source.replaceAll('_', '-')}>
                  {#each placeholderParts(r.source_text) as part, i (i)}
                    {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
                  {/each}
                </span>
              </span>

              <span class="dst-col">
                <span class="row-text dst-val" lang={job.target.replaceAll('_', '-')}>
                  {#each placeholderParts(shownText(r) ?? '—') as part, i (i)}
                    {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
                  {/each}
                </span>
                {#if r.errors.length > 0}
                  <ReviewIssues {wb} messages={r.errors} source={r.source_text}
                    tone={r.status === 'failed' ? 'bad' : r.status === 'warning' ? 'warn' : null}
                    fallback={wb.text[r.status]} />
                {:else if r.reviewed || r.status !== 'passed'}
                  <small class="row-badge">{r.reviewed ? wb.text.reviewed : wb.text[r.status]}</small>
                {/if}
              </span>
            </button>

            <button
              type="button"
              class="icon-control quiet edit-btn"
              aria-label={`${wb.text.edit} · ${r.id.key}`}
              title={wb.text.edit}
              disabled={!!d.busy}
              onclick={() => { onFocusRow?.(pageIdx); if (isOpen) d.editing = null; else d.edit(r); }}
            >
              <Pencil size={15} />
            </button>

            {#if isOpen}
              <div class="review-open-editor">
                {#if adj?.prev}
                  <div class="neighbour-line">
                    <span class="nb-tag">{f.revPrevLine}</span>
                    <span class="nb-src truncate" title={adj.prev.source_text}>{adj.prev.source_text}</span>
                    <span class="nb-dst truncate" title={shownText(adj.prev) ?? ''}>{shownText(adj.prev) ?? '—'}</span>
                  </div>
                {/if}

                <textarea
                  class="text-input edit-area"
                  {@attach reveal}
                  aria-label={`${wb.text.edit} · ${r.id.key}`}
                  bind:value={d.editText}
                  disabled={!!d.busy}
                  rows="3"
                  lang={job.target.replaceAll('_', '-')}
                  onkeydown={(e) => {
                    if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); d.editing = null; }
                    if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && !e.isComposing) { e.preventDefault(); prepare(r); }
                  }}
                ></textarea>

                <div class="editor-actions">
                  <button type="button" class="btn btn-sm btn-primary" disabled={!!d.busy} onclick={() => prepare(r)}>
                    {wb.text.preview}
                  </button>
                  <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy || job.is_mock}
                    onclick={() => void d.retranslate([r])}>
                    <RefreshCw size={14} aria-hidden="true" />{wb.text.retranslate}
                  </button>
                  {#if !job.is_mock}<RetranslatePrice {wb} {d} rows={[r]} />{/if}
                  <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy} onclick={() => void d.keepSource([r])}>
                    {t.keepSource}
                  </button>
                  <button type="button" class="btn btn-sm btn-ghost end" disabled={!!d.busy} onclick={() => (d.editing = null)}>
                    {wb.text.cancel}
                  </button>
                </div>

                {#if adj?.next}
                  <div class="neighbour-line">
                    <span class="nb-tag">{f.revNextLine}</span>
                    <span class="nb-src truncate" title={adj.next.source_text}>{adj.next.source_text}</span>
                    <span class="nb-dst truncate" title={shownText(adj.next) ?? ''}>{shownText(adj.next) ?? '—'}</span>
                  </div>
                {/if}
              </div>
            {/if}
          </div>
        {/each}
      {/if}
    </div>
  {/each}
</div>

<style>
  .review-list { display: flex; flex-direction: column; }
  .list-head {
    display: grid;
    grid-template-columns: 48px minmax(0, 1fr) minmax(0, 1.05fr) 40px;
    gap: 12px;
    align-items: center;
    padding: 10px 14px;
    background: var(--bg-deep);
    border-bottom: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--fg-muted);
  }
  .head-check { display: inline-flex; align-items: center; }

  .review-group-head {
    width: 100%;
    min-height: 40px;
    padding: 8px 14px;
    background: var(--bg-deep);
    border-top: 1px solid var(--line-soft);
    border-bottom: 1px solid var(--line-soft);
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }
  .file-group:first-of-type .review-group-head { border-top: none; }
  .group-left { display: flex; align-items: center; gap: 7px; min-width: 0; }
  .group-left strong { color: var(--fg); font-size: var(--fs-sm); font-weight: 650; flex: none; }
  .group-path { font-family: var(--font-mono); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .group-stats { display: inline-flex; gap: 8px; flex: none; font-variant-numeric: tabular-nums; }
  .group-left :global(.cream-ic) { color: var(--cream); flex: none; }

  .review-item {
    display: grid;
    grid-template-columns: 48px minmax(0, 1fr) 40px;
    gap: 8px 12px;
    padding: 10px 14px;
    align-items: start;
    border-top: 1px solid var(--line-soft);
  }
  .review-item:hover { background: var(--surface-2); }
  .review-item.is-picked { background: var(--cream-soft); }
  .review-item.is-open { background: var(--surface-2); box-shadow: inset 3px 0 0 var(--cream); }

  .check-col { display: flex; align-items: center; gap: 8px; padding-top: 8px; }
  .check-col input { width: 16px; height: 16px; }
  .st-icon { display: grid; place-items: center; }

  .row-content-btn {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.05fr);
    gap: 8px 14px;
    min-height: 40px;
    padding: 4px 0;
    align-items: start;
    width: 100%;
  }
  .src-col, .dst-col { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .row-key { font-family: var(--font-mono); font-size: var(--fs-xs); color: var(--fg-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .row-text { font-size: var(--fs-sm); color: var(--fg-2); overflow-wrap: anywhere; white-space: pre-wrap; }
  .dst-val { color: var(--fg); }
  .row-badge { font-size: var(--fs-xs); color: var(--fg-muted); }
  .edit-btn { flex: none; }

  .review-open-editor {
    grid-column: 1 / -1;
    scroll-margin-block: calc(var(--chrome-h) + 90px) 24px;
    margin-top: 4px;
    padding: 14px;
    border-radius: var(--radius-card);
    background: var(--bg);
    border: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }
  .edit-area { min-height: 82px; resize: vertical; background: var(--bg-deep); }
  .editor-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .editor-actions .end { margin-inline-start: auto; }

  .neighbour-line {
    display: grid;
    grid-template-columns: 52px minmax(0, 1fr) minmax(0, 1fr);
    gap: 10px;
    font-size: var(--fs-xs);
    color: var(--fg-subtle);
    padding: 6px 10px;
    border-radius: 4px;
    background: var(--bg-deep);
  }
  .nb-tag { font-weight: 600; color: var(--fg-muted); }

  @media (max-width: 780px) {
    .list-head { display: none; }
    .row-content-btn { grid-template-columns: minmax(0, 1fr); }
    .neighbour-line { grid-template-columns: 52px minmax(0, 1fr); }
    .nb-dst { grid-column: 2; }
  }
</style>
