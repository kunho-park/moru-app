<script lang="ts">
  import { Check, CircleAlert, Image as ImageIcon, RefreshCw, Search, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { copy as baseCopy } from './copy';
  import { fmt } from './flowCopy';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import { leftByKey, pictureLeftReason, pictureOrigin, type PictureGroup } from './mapPictures';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import { reviewCopy } from './reviewCopy';
  import ReviewIssues from './ReviewIssues.svelte';
  import ReviewLook from './ReviewLook.svelte';
  import { pictureGroupLook } from './reviewLook';
  import { issueLines, placeholderParts, shownText } from './reviewText';
  import type { WorkbenchState } from './state.svelte';

  let { wb, d, job }: { wb: WorkbenchState; d: ReviewDesk; job: Job } = $props();

  let t = $derived(reviewCopy(wb.locale));
  let base = $derived(baseCopy(wb.locale));
  let num = $derived(new Intl.NumberFormat(wb.locale));

  let filter = $state<'all' | 'issues'>('all');
  let query = $state('');
  let drafts = new SvelteMap<string, string>();
  let rowErrors = new SvelteMap<string, string[]>();
  let savingPicture = $state<string | null>(null);
  let visiblePictures = new SvelteMap<string, boolean>();

  let issuePictureCount = $derived.by(() => {
    let count = 0;
    for (const group of d.pictureGroups) {
      const entry = d.pictures.get(group.picture);
      const hasLeft = Boolean(entry?.data?.left.length);
      const hasErr = entry?.status === 'gone' || entry?.status === 'error';
      if (group.issues > 0 || hasLeft || hasErr) count++;
    }
    return count;
  });

  let shownGroups = $derived.by(() => {
    const q = query.trim().toLocaleLowerCase();
    return d.pictureGroups
      .map((group, index) => ({ group, index }))
      .filter(({ group }) => {
        if (filter === 'issues') {
          const entry = d.pictures.get(group.picture);
          const flagged = group.issues > 0 || Boolean(entry?.data?.left.length) || entry?.status === 'gone' || entry?.status === 'error';
          if (!flagged) return false;
        }
        if (!q) return true;
        return group.rows.some(r =>
          r.source_text.toLocaleLowerCase().includes(q)
          || (r.translated_text ?? '').toLocaleLowerCase().includes(q),
        );
      });
  });

  // Load the first pictures right away and redraw any visible picture whose lines changed.
  $effect(() => {
    const groups = shownGroups;
    for (let i = 0; i < groups.length; i++) {
      const { group } = groups[i]!;
      if (i < 3 || visiblePictures.get(group.picture)) {
        void d.pictures.ensure(group.picture, group.revision);
      }
    }
  });

  function observePicture(node: HTMLElement, picture: string) {
    if (typeof IntersectionObserver === 'undefined') {
      visiblePictures.set(picture, true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some(e => e.isIntersecting)) {
          visiblePictures.set(picture, true);
          observer.disconnect();
        }
      },
      { rootMargin: '320px 0px' },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }

  function currentValue(row: ReviewRow): string {
    const key = rowKey(row.id);
    return drafts.has(key) ? drafts.get(key)! : (shownText(row) ?? '');
  }

  function isDirty(row: ReviewRow): boolean {
    const key = rowKey(row.id);
    return drafts.has(key) && drafts.get(key) !== (shownText(row) ?? '');
  }

  function dirtyRows(group: PictureGroup): ReviewRow[] {
    return group.rows.filter(isDirty);
  }

  function setDraft(row: ReviewRow, value: string) {
    const key = rowKey(row.id);
    const saved = shownText(row) ?? '';
    if (value === saved) drafts.delete(key);
    else drafts.set(key, value);
    rowErrors.delete(key);
  }

  function resetGroup(group: PictureGroup) {
    for (const row of group.rows) {
      const key = rowKey(row.id);
      drafts.delete(key);
      rowErrors.delete(key);
    }
  }

  async function applyRows(group: PictureGroup, rows: ReviewRow[]) {
    if (!rows.length || d.busy) return;
    const edits = rows.map(row => ({ id: row.id, text: currentValue(row) }));
    savingPicture = group.picture;
    try {
      const issues = await d.commitEdits(edits);
      if (issues.length > 0) {
        const key = rowKey(rows[0]!.id);
        rowErrors.set(key, issues.map(msg => issueLines([msg], t, rows[0]!.source_text, msg)[0] ?? msg));
        return;
      }
      for (const row of rows) {
        const key = rowKey(row.id);
        drafts.delete(key);
        rowErrors.delete(key);
      }
    } finally {
      savingPicture = null;
    }
  }

  async function keepSourceRow(group: PictureGroup, row: ReviewRow) {
    if (d.busy) return;
    setDraft(row, row.source_text);
    await applyRows(group, [row]);
  }

  function fieldRows(row: ReviewRow): number {
    const text = currentValue(row);
    const lines = Math.max(row.source_text.split('\n').length, text.split('\n').length);
    if (lines > 1) return Math.min(4, lines);
    return text.length > 42 || row.source_text.length > 42 ? 2 : 1;
  }

  function onFieldKeydown(event: KeyboardEvent, group: PictureGroup, row: ReviewRow) {
    if (event.isComposing || event.keyCode === 229) return;
    const key = rowKey(row.id);
    if (event.key === 'Escape') {
      event.preventDefault();
      drafts.delete(key);
      rowErrors.delete(key);
      return;
    }
    const multiline = row.source_text.includes('\n');
    const submitSingle = !multiline && event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
    const submitCtrl = event.key === 'Enter' && (event.ctrlKey || event.metaKey);
    if ((submitSingle || submitCtrl) && isDirty(row)) {
      event.preventDefault();
      void applyRows(group, [row]);
    }
  }
</script>

<div class="pics-wrap">
  <div class="pics-toolbar">
    <div class="chip-row" role="group" aria-label={wb.text.review}>
      <button
        type="button"
        class={['chip-btn', { 'is-active': filter === 'all' }]}
        aria-pressed={filter === 'all'}
        onclick={() => (filter = 'all')}
      >
        <span>{t.pictureFilterAll}</span>
        <span class="chip-num">{num.format(d.pictureGroups.length)}</span>
      </button>
      {#if issuePictureCount > 0}
        <button
          type="button"
          class={['chip-btn', { 'is-active': filter === 'issues' }]}
          aria-pressed={filter === 'issues'}
          onclick={() => (filter = 'issues')}
        >
          <TriangleAlert size={14} class="warning-text" aria-hidden="true" />
          <span>{t.pictureFilterIssues}</span>
          <span class="chip-num">{num.format(issuePictureCount)}</span>
        </button>
      {/if}
    </div>

    <label class="search-field">
      <Search size={15} aria-hidden="true" />
      <input
        type="search"
        aria-label={wb.text.reviewSearch}
        placeholder={wb.text.reviewSearch}
        bind:value={query}
      />
    </label>

    {#if d.lastBatch}
      <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy}
        onclick={() => d.lastBatch && void d.undo(d.lastBatch.id)}>
        <Undo2 size={14} aria-hidden="true" />{wb.text.undo} <kbd class="kbd">Ctrl+Z</kbd>
      </button>
    {/if}

    <button type="button" class="icon-control quiet" title={wb.text.refresh} aria-label={wb.text.refresh}
      disabled={!!d.busy} onclick={() => void d.reload()}>
      <RefreshCw size={16} />
    </button>
  </div>

  {#if shownGroups.length === 0}
    <div class="plate plate-pad empty-pics">
      <ImageIcon size={22} class="subtle" aria-hidden="true" />
      <p class="fact-line">{t.pictureEmpty}</p>
    </div>
  {:else}
    <div class="pics-list">
      {#each shownGroups as { group, index } (group.picture)}
        {@const origin = pictureOrigin(group, index, d.places, wb.locale, n => fmt(t.pictureTitle, { n: num.format(n) }))}
        {@const look = pictureGroupLook(group.picture, group.file, group.revision, index, d, wb.locale)}
        {@const entry = d.pictures.get(group.picture) ?? null}
        {@const leftMap = leftByKey(entry?.data)}
        {@const pending = dirtyRows(group)}
        {@const isSaving = savingPicture === group.picture}
        <article class="plate pic-card" {@attach (node) => observePicture(node, group.picture)}>
          <header class="pic-card-head">
            <div class="pic-card-title">
              <strong>{origin.title}</strong>
              {#if origin.file}
                <code class="pic-origin-file mono" title={group.file}>{origin.file}</code>
              {/if}
              <span class="pill">{fmt(t.rows, { n: num.format(group.rows.length) })}</span>
              {#if group.issues > 0}
                <span class="pill pill-warn">
                  <TriangleAlert size={12} aria-hidden="true" />
                  {num.format(group.issues)}
                </span>
              {/if}
              {#if leftMap.size > 0}
                <span class="pill pill-warn">{t.pictureNotDrawn}</span>
              {/if}
            </div>

            {#if pending.length > 0}
              <div class="pic-card-actions">
                <button
                  type="button"
                  class="btn btn-sm btn-ghost"
                  disabled={!!d.busy}
                  onclick={() => resetGroup(group)}
                >
                  {base.cancel}
                </button>
                <button
                  type="button"
                  class="btn btn-sm btn-primary"
                  disabled={!!d.busy}
                  onclick={() => void applyRows(group, pending)}
                >
                  <Check size={14} aria-hidden="true" />
                  {pending.length === 1
                    ? t.pictureApply
                    : fmt(t.pictureApplyAll, { n: num.format(pending.length) })}
                </button>
              </div>
            {/if}
          </header>

          <div class="pic-card-body">
            <div class="pic-card-visual">
              <ReviewLook
                {look}
                locale={wb.locale}
                maxHeight={440}
                deskBusy={Boolean(d.busy) || isSaving}
                showLeftSummary={false}
              />
            </div>

            <div class="pic-card-lines">
              {#each group.rows as row, lineIdx (rowKey(row.id))}
                {@const key = rowKey(row.id)}
                {@const dirty = isDirty(row)}
                {@const undrawn = leftMap.get(row.id.key)}
                {@const errs = rowErrors.get(key)}
                <div class={['pic-line', { 'is-dirty': dirty, 'is-warn': Boolean(undrawn) || row.status === 'warning', 'is-bad': row.status === 'failed' }]}>
                  <div class="pic-line-head">
                    <span class="pic-line-num mono">{lineIdx + 1}</span>
                    <span class="pic-line-src" lang={job.source.replaceAll('_', '-')}>
                      {#each placeholderParts(row.source_text) as part, i (i)}
                        {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
                      {/each}
                    </span>
                    {#if row.reviewed && !dirty && !undrawn && row.status === 'passed'}
                      <Check size={14} class="ok-text pic-line-check" aria-hidden="true" />
                    {/if}
                  </div>

                  <textarea
                    class="text-input pic-line-input"
                    aria-label={`${fmt(t.pictureTitle, { n: num.format(index + 1) })} · ${lineIdx + 1}`}
                    placeholder={t.picturePlaceholder}
                    rows={fieldRows(row)}
                    value={currentValue(row)}
                    disabled={!!d.busy}
                    lang={job.target.replaceAll('_', '-')}
                    oninput={(event) => setDraft(row, event.currentTarget.value)}
                    onkeydown={(event) => onFieldKeydown(event, group, row)}
                  ></textarea>

                  {#if undrawn}
                    <div class="pic-line-warn" role="status">
                      <TriangleAlert size={13} class="warning-text" aria-hidden="true" />
                      <span>{pictureLeftReason(undrawn, wb.locale)}</span>
                    </div>
                  {/if}

                  {#if row.errors.length > 0}
                    <ReviewIssues
                      {wb}
                      messages={row.errors}
                      source={row.source_text}
                      tone={row.status === 'failed' ? 'bad' : row.status === 'warning' ? 'warn' : null}
                      fallback={wb.text[row.status]}
                    />
                  {/if}

                  {#if errs?.length}
                    <div class="pic-line-err" role="alert">
                      <CircleAlert size={13} class="danger-text" aria-hidden="true" />
                      <span>{errs.join(' · ')}</span>
                    </div>
                  {/if}

                  {#if dirty || row.status === 'failed' || row.status === 'warning' || undrawn}
                    <div class="pic-line-foot">
                      {#if dirty}
                        <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy}
                          onclick={() => void applyRows(group, [row])}>
                          <Check size={13} aria-hidden="true" />{t.pictureApply}
                        </button>
                        <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy}
                          onclick={() => { drafts.delete(key); rowErrors.delete(key); }}>
                          {base.cancel}
                        </button>
                      {/if}
                      {#if !dirty && row.translated_text !== row.source_text}
                        <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy}
                          onclick={() => void keepSourceRow(group, row)}>
                          {t.keepSource}
                        </button>
                      {/if}
                      {#if !dirty && !job.is_mock && (row.status === 'failed' || row.status === 'warning')}
                        <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy}
                          onclick={() => void d.retranslate([row])}>
                          <RefreshCw size={13} aria-hidden="true" />{wb.text.retranslate}
                        </button>
                      {/if}
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          </div>
        </article>
      {/each}
    </div>
  {/if}
</div>

<style>
  .pics-wrap { display: flex; flex-direction: column; gap: 14px; min-width: 0; }

  .pics-toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }
  .chip-num { font-size: var(--fs-xs); color: var(--fg-muted); }
  .search-field {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1 1 200px;
    min-width: 150px;
    min-height: 40px;
    padding: 0 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--fg-muted);
  }
  .search-field:focus-within { border-color: var(--cream); }
  .search-field input { min-width: 0; width: 100%; min-height: 38px; background: transparent; color: var(--fg); font-size: var(--fs-sm); outline: none; }

  .empty-pics {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
    padding: 40px 20px;
    text-align: center;
  }

  .pics-list { display: flex; flex-direction: column; gap: 16px; }

  .pic-card { overflow: hidden; display: flex; flex-direction: column; }
  .pic-card-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 16px;
    min-height: 52px;
    background: var(--bg-deep);
    border-bottom: 1px solid var(--line-soft);
  }
  .pic-card-title { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .pic-card-title strong { font-size: var(--fs-base); font-weight: 650; color: var(--fg); }
  .pic-origin-file { font-size: var(--fs-xs); color: var(--fg-muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 28ch; }
  .pic-card-actions { display: flex; align-items: center; gap: 6px; }

  .pic-card-body {
    display: grid;
    grid-template-columns: minmax(0, 1.42fr) minmax(260px, 0.9fr);
    gap: 14px;
    padding: 14px 16px;
    align-items: start;
  }
  @media (max-width: 1020px) {
    .pic-card-body {
      grid-template-columns: minmax(0, 1.55fr) minmax(242px, 0.82fr);
      gap: 12px;
      padding: 12px;
    }
  }

  .pic-card-visual { min-width: 0; }
  @media (min-width: 861px) {
    .pic-card-visual { position: sticky; top: calc(var(--chrome-h) + 14px); }
  }

  .pic-card-lines { display: flex; flex-direction: column; gap: 10px; min-width: 0; }

  .pic-line {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 11px 12px;
    border-radius: var(--radius-card);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
    transition: border-color var(--dur-fast) ease, background-color var(--dur-fast) ease;
  }
  .pic-line.is-dirty {
    border-color: var(--sage);
    background: var(--sage-soft);
  }
  .pic-line.is-warn { border-color: color-mix(in srgb, var(--warn) 45%, var(--line)); }
  .pic-line.is-bad { border-color: color-mix(in srgb, var(--danger) 45%, var(--line)); }

  .pic-line-head { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
  .pic-line-num {
    font-size: var(--fs-xs);
    color: var(--fg-subtle);
    font-variant-numeric: tabular-nums;
    flex: none;
    min-width: 1.6ch;
  }
  .pic-line-src {
    font-family: var(--font-en);
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
    flex: 1;
    min-width: 0;
  }
  .pic-line-head :global(.pic-line-check) { flex: none; align-self: center; }

  .pic-line-input {
    min-height: 40px;
    padding: 8px 11px;
    font-size: var(--fs-sm);
    line-height: var(--leading-ui);
    background: var(--bg);
    resize: vertical;
  }

  .pic-line-warn, .pic-line-err {
    display: flex;
    align-items: flex-start;
    gap: 6px;
    font-size: var(--fs-xs);
    color: var(--fg-2);
    line-height: var(--leading-ui);
  }
  .pic-line-warn :global(svg), .pic-line-err :global(svg) { flex: none; margin-top: 2px; }
  .pic-line-err { color: var(--danger); }

  .pic-line-foot {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }

  @media (max-width: 860px) {
    .pic-card-body { grid-template-columns: minmax(0, 1fr); gap: 14px; padding: 12px; }
  }
</style>
