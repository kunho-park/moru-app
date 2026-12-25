<script lang="ts">
  import { BookOpen, Check, ChevronLeft, ChevronRight, CircleX, History, Image as ImageIcon, Map as MapIcon, Merge, Pencil, RefreshCw, Search, TriangleAlert, Undo2, X } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { copy as baseCopy } from './copy';
  import { flowCopy, fmt, kindLabel } from './flowCopy';
  import { errorDetail, rowKey, type Job, type ReviewRow, type ReviewTerm, type TextKind } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { mapList } from './mapCopy';
  import Notice from './Notice.svelte';
  import ReviewBatchTools from './ReviewBatchTools.svelte';
  import type { ReviewDesk, ReviewTool } from './ReviewDesk.svelte';
  import ReviewFixes from './ReviewFixes.svelte';
  import ReviewFocus from './ReviewFocus.svelte';
  import ReviewMapScenes from './ReviewMapScenes.svelte';
  import ReviewPictures from './ReviewPictures.svelte';
  import ReviewTable from './ReviewTable.svelte';
  import { reviewCopy } from './reviewCopy';
  import { diagnostic, shownText } from './reviewText';
  import { jobName, type WorkbenchState } from './state.svelte';

  let {
    wb,
    job,
    deskOverride = null,
    initialTab = 'lines',
    onOpenPictures,
  }: {
    wb: WorkbenchState;
    job: Job;
    deskOverride?: ReviewDesk | null;
    initialTab?: 'lines' | 'table' | 'map' | 'pictures';
    onOpenPictures?: () => void;
  } = $props();

  let d = $derived(deskOverride ?? (wb.reviewDesk?.id === job.id ? wb.reviewDesk : null));
  let t = $derived(reviewCopy(wb.locale));
  let f = $derived(flowCopy(wb.locale));
  let base = $derived(baseCopy(wb.locale));
  const rowCount = (n: number) => fmt(t.rows, { n: wb.number(n) });

  const stateFilters = ['all', 'withheld', 'failed', 'warning', 'edited'] as const;
  type StateFilter = typeof stateFilters[number];
  type SideTab = 'terms' | 'fixes' | 'history';

  let deskTab = $state<'focus' | 'lines' | 'map' | 'pictures'>(
    untrack(() => initialTab === 'map' ? 'map' : initialTab === 'pictures' ? 'pictures' : initialTab === 'table' ? 'lines' : 'focus')
  );
  let pickedTab = $state(false);
  let sideTab = $state<SideTab>('terms');
  let mode = $state<ReviewTool | null>(null);
  let fileFilter = $state('all');
  let kindFilter = $state<'all' | TextKind>('all');
  let page = $state(0);
  let focusIdx = $state(0);
  let triageRow = $state<ReviewRow | null>(null);
  const size = 40;

  let termQuery = $state('');
  let jobTerms = $state.raw<ReviewTerm[]>([]);
  let loadedTermsId: string | null = null;
  let termsLoaded = $state(false);
  let termsError = $state<string | null>(null);

  const kindOf = (file: string): TextKind => d?.places.get(file)?.kind ?? (file.startsWith('level.dat!/') ? 'world' : 'language');
  /** The mod by the name it gives itself, else the file's own. */
  const nameOf = (file: string) => d?.places.get(file)?.name ?? mapList(file, wb.locale) ?? laneName(file, wb.locale);

  let attentionRows = $derived.by(() => {
    if (!d) return [];
    return d.rows.filter((r) => !r.reviewed && (r.status === 'failed' || r.status === 'warning' || d.withheld.has(rowKey(r.id))));
  });

  // Open on the one-at-a-time queue when lines need a look; jump straight to the table otherwise.
  $effect(() => {
    if (d?.loaded && !pickedTab && initialTab !== 'map' && initialTab !== 'pictures' && initialTab !== 'table') {
      deskTab = attentionRows.length > 0 ? 'focus' : 'lines';
    }
  });

  let hasMapPictures = $derived(Boolean(d && (d.pictureGroups.length > 0 || (job.is_map && initialTab === 'pictures'))));

  let fileOptions = $derived.by(() => {
    if (!d) return [];
    const counts = new Map<string, number>();
    for (const r of d.rows) {
      const name = nameOf(r.id.file);
      counts.set(name, (counts.get(name) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1]).map(([name, count]) => ({ name, count }));
  });

  let kindOptions = $derived.by(() => {
    if (!d) return [];
    const counts = new Map<TextKind, number>();
    for (const r of d.rows) {
      const k = kindOf(r.id.file);
      counts.set(k, (counts.get(k) ?? 0) + 1);
    }
    return [...counts.entries()].sort((a, b) => b[1] - a[1]);
  });

  let refinedRows = $derived.by(() => {
    if (!d) return [];
    let list = d.filtered;
    if (fileFilter !== 'all') list = list.filter((r) => nameOf(r.id.file) === fileFilter);
    if (kindFilter !== 'all') list = list.filter((r) => kindOf(r.id.file) === kindFilter);
    if (deskTab === 'map') {
      // As a player meets them: scene by scene, what is in none at the end.
      const desk = d;
      const at = (r: ReviewRow) => desk.sceneAt(r) ?? Infinity;
      list = list.filter((r) => kindOf(r.id.file) === 'world').toSorted((a, b) => (at(a) < at(b) ? -1 : at(a) > at(b) ? 1 : 0));
    }
    return list;
  });

  let pages = $derived(Math.max(1, Math.ceil(refinedRows.length / size)));
  let current = $derived(Math.min(page, pages - 1));
  let visible = $derived(refinedRows.slice(current * size, (current + 1) * size));
  let focusedRow = $derived(
    deskTab === 'focus'
      ? triageRow ?? attentionRows[0] ?? null
      : d?.editing ? d.byKey.get(d.editing) ?? visible[focusIdx] ?? null : visible[focusIdx] ?? null
  );

  let picked = $derived.by(() => {
    let failed = 0, warning = 0, approvable = false;
    if (d) for (const r of d.selection.values()) {
      if (r.status === 'failed') failed++;
      else if (r.status === 'warning') warning++;
      if (r.translated_text !== null) approvable = true;
    }
    return { failed, warning, approvable };
  });

  let fixCount = $derived(d ? [...d.corrected.values()].reduce((sum, g) => sum + g.length, 0) : 0);

  let matchedTerms = $derived.by(() => {
    const src = focusedRow?.source_text.toLocaleLowerCase() ?? '';
    const q = termQuery.trim().toLocaleLowerCase();
    const list = q
      ? jobTerms.filter((item) => item.source.toLocaleLowerCase().includes(q) || item.target.toLocaleLowerCase().includes(q))
      : jobTerms;
    if (!src) return { matched: [] as ReviewTerm[], rest: list.slice(0, 60) };
    const matched: ReviewTerm[] = [];
    const rest: ReviewTerm[] = [];
    for (const item of list) {
      if (src.includes(item.source.toLocaleLowerCase())) matched.push(item);
      else if (rest.length < 40) rest.push(item);
    }
    return { matched, rest };
  });

  $effect(() => {
    const desk = d;
    if (desk) untrack(() => { void desk.ensureLoaded(); });
  });

  $effect(() => {
    const desk = d;
    if (!desk || !desk.loaded) return;
    if (loadedTermsId === desk.id) return;
    let active = true;
    loadedTermsId = desk.id;
    untrack(() => {
      termsLoaded = false;
      desk.client.call('review_terms', { id: desk.id, query: '' }).then(
        (res) => { if (active) { jobTerms = res; termsLoaded = true; termsError = null; } },
        (err) => { if (active) { termsLoaded = true; termsError = errorDetail(err); } },
      );
    });
    return () => { active = false; };
  });

  function edit(row: ReviewRow) {
    if (!d) return;
    pickedTab = true;
    deskTab = 'lines';
    const key = rowKey(row.id);
    if (!refinedRows.some((r) => rowKey(r.id) === key)) {
      d.query = '';
      d.filters.clear();
      fileFilter = 'all';
      kindFilter = 'all';
    }
    const index = refinedRows.findIndex((r) => rowKey(r.id) === key);
    if (index >= 0) {
      page = Math.floor(index / size);
      focusIdx = index % size;
    }
    d.edit(row);
  }

  function closeTool() {
    d?.clearDraft();
    mode = null;
  }

  function toggleTool(next: ReviewTool) {
    d?.clearDraft();
    mode = mode === next ? null : next;
  }

  function toggleFilter(key: StateFilter) {
    if (!d) return;
    if (key === 'all') d.filters.clear();
    else if (d.filters.has(key)) d.filters.delete(key);
    else d.filters.add(key);
    d.selection.clear();
    page = 0;
    focusIdx = 0;
    closeTool();
  }

  function approve() {
    const desk = d;
    if (!desk) return;
    const edits = [...desk.selection.values()].flatMap((r) => {
      const text = shownText(r);
      return text === null ? [] : [{ id: r.id, text }];
    });
    if (!edits.length) return;
    closeTool();
    void desk.run('preview', async () => desk.stage(await desk.client.call('review_edit', { id: desk.id, edits })));
  }

  function onShortcut(event: KeyboardEvent) {
    if (!d?.loaded || d.busy || wb.dialog || event.defaultPrevented || event.isComposing || event.repeat) return;
    const el = event.target instanceof HTMLElement ? event.target : null;
    if (el?.closest('textarea,select,input:not([type=checkbox]),[contenteditable=true],dialog')) return;
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey) {
      if (event.key.toLowerCase() === 'z' && d.lastBatch) {
        event.preventDefault();
        closeTool();
        void d.undo(d.lastBatch.id);
      } else if (event.key.toLowerCase() === 'a' && deskTab !== 'focus' && deskTab !== 'pictures') {
        event.preventDefault();
        for (const r of refinedRows) d.select(r, true);
        d.clearDraft();
      }
      return;
    }
    if (deskTab === 'focus' || deskTab === 'pictures' || deskTab === 'map') return;
    if (!event.ctrlKey && !event.metaKey && !event.altKey && visible.length > 0 && !d.editing) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        focusIdx = Math.min(visible.length - 1, focusIdx + 1);
      } else if (event.key === 'ArrowUp') {
        event.preventDefault();
        focusIdx = Math.max(0, focusIdx - 1);
      } else if (event.key === 'Enter' && visible[focusIdx] && !el?.closest('button,a,summary')) {
        event.preventDefault();
        d.edit(visible[focusIdx]!);
      }
    }
  }
</script>

<svelte:window onkeydown={onShortcut} />

{#if d}
  <section class="review-shell stage-enter" aria-label={wb.text.review} aria-busy={!!d.busy}>
    <header class="review-head">
      <div class="review-head-left">
        <h1 class="hero-title-sm name-original">{jobName(job)}</h1>
        <span class="fact-line">
          <span>{wb.languagePair(job)}</span>
          <span class="fact-dot" aria-hidden="true"></span>
          <span>{deskTab === 'focus' ? f.revFocusHint : deskTab === 'pictures' ? f.revPicturesHint : deskTab === 'map' ? f.revMapHint : f.revKeyboardHint}</span>
        </span>
      </div>

      <div class="chip-row" role="tablist" aria-label={wb.text.review}>
        <button type="button" role="tab" aria-selected={deskTab === 'focus'} class={['chip-btn', { 'is-active': deskTab === 'focus' }]}
          onclick={() => { pickedTab = true; deskTab = 'focus'; }}>
          {f.revTabFocus}
          {#if d.loaded && attentionRows.length > 0}
            <span class="chip-num">{wb.number(attentionRows.length)}</span>
          {/if}
        </button>
        <button type="button" role="tab" aria-selected={deskTab === 'lines'} class={['chip-btn', { 'is-active': deskTab === 'lines' }]}
          onclick={() => { pickedTab = true; deskTab = 'lines'; }}>
          {f.revTabTable}
          {#if d.loaded}
            <span class="chip-num">{wb.number(d.rows.length)}</span>
          {/if}
        </button>
        {#if job.is_map || kindOptions.some(([k]) => k === 'world')}
          <button type="button" role="tab" aria-selected={deskTab === 'map'} class={['chip-btn', { 'is-active': deskTab === 'map' }]}
            onclick={() => { pickedTab = true; deskTab = 'map'; }}>
            <MapIcon size={15} aria-hidden="true" />{f.revTabMap}
          </button>
        {/if}
        {#if hasMapPictures}
          <button type="button" role="tab" aria-selected={deskTab === 'pictures'} class={['chip-btn', { 'is-active': deskTab === 'pictures' }]}
            onclick={() => { pickedTab = true; deskTab = 'pictures'; }}>
            <ImageIcon size={15} aria-hidden="true" />{f.revTabMapPictures}
            {#if d.loaded && d.pictureGroups.length > 0}
              <span class="chip-num">{wb.number(d.pictureGroups.length)}</span>
            {/if}
          </button>
        {/if}
        {#if onOpenPictures && !job.is_map}
          <button type="button" class="chip-btn" onclick={onOpenPictures}>
            <ImageIcon size={15} aria-hidden="true" />{f.revTabPictures}
          </button>
        {/if}
      </div>
    </header>

    {#if deskTab !== 'focus' && deskTab !== 'pictures' && deskTab !== 'map'}
      <!-- State chips, Mod/File filter, Kind filter, Search -->
      <div class="review-toolbar">
        {#each stateFilters as key (key)}
          {#if key !== 'withheld' || d.counts.withheld > 0}
            <button
              type="button"
              class="chip-btn"
              aria-pressed={key === 'all' ? !d.filters.size : d.filters.has(key)}
              disabled={!d.loaded || !!d.busy}
              onclick={() => toggleFilter(key)}
            >
              {#if key === 'failed'}<CircleX size={14} class="danger-text" aria-hidden="true" />
              {:else if key === 'warning'}<TriangleAlert size={14} class="warning-text" aria-hidden="true" />
              {:else if key === 'edited'}<Pencil size={14} aria-hidden="true" />{/if}
              <span>{key === 'edited' ? t.edited : key === 'withheld' ? f.revWithheld : wb.text[key]}</span>
              <span class="chip-num">{d.loaded ? wb.number(d.counts[key]) : '—'}</span>
            </button>
          {/if}
        {/each}

        {#if fileOptions.length > 1}
          <select class="select-input" aria-label={f.revAllMods} bind:value={fileFilter} onchange={() => { page = 0; focusIdx = 0; }}>
            <option value="all">{f.revAllMods}</option>
            {#each fileOptions as { name, count } (name)}
              <option value={name}>{name} ({wb.number(count)})</option>
            {/each}
          </select>
        {/if}

        {#if kindOptions.length > 1}
          <select class="select-input" aria-label={f.revAllKinds} bind:value={kindFilter} onchange={() => { page = 0; focusIdx = 0; }}>
            <option value="all">{f.revAllKinds}</option>
            {#each kindOptions as [k, count] (k)}
              <option value={k}>{kindLabel(k, base)} ({wb.number(count)})</option>
            {/each}
          </select>
        {/if}

        <label class="search-field">
          <Search size={15} aria-hidden="true" />
          <input
            type="search"
            aria-label={wb.text.reviewSearch}
            placeholder={wb.text.reviewSearch}
            bind:value={d.query}
            disabled={!!d.busy}
            oninput={() => { page = 0; focusIdx = 0; closeTool(); }}
          />
        </label>
      </div>
    {/if}

    {#if d.problem}
      <Notice text={wb.text} notice={{ title: 'error', cause: diagnostic(d.problem, t) ?? undefined, detail: d.problem }}
        dismiss={() => { if (d) d.problem = null; }} />
    {/if}

    {#if d.loaded}
      {#if deskTab !== 'focus' && deskTab !== 'pictures' && deskTab !== 'map'}
        <!-- Bulk action bar -->
        <div class={['review-bulk-bar', { 'has-sel': d.selection.size > 0 }]} role="toolbar" aria-label={wb.text.selected}>
          {#if d.selection.size > 0}
            <strong class="sel-count"><Check size={15} aria-hidden="true" />{rowCount(d.selection.size)}</strong>
          {/if}
          <button type="button" class="btn btn-sm btn-secondary" aria-pressed={mode === 'replace'} disabled={!!d.busy || !d.rows.length}
            onclick={() => toggleTool('replace')}><Search size={14} aria-hidden="true" />{wb.text.replace}</button>
          <button type="button" class="btn btn-sm btn-secondary" aria-pressed={mode === 'term'} disabled={!!d.busy || !d.rows.length}
            onclick={() => toggleTool('term')}><BookOpen size={14} aria-hidden="true" />{t.terms}</button>
          <button type="button" class="btn btn-sm btn-secondary" aria-pressed={mode === 'unify'} disabled={!!d.busy || !d.rows.length}
            onclick={() => toggleTool('unify')}>
            <Merge size={14} aria-hidden="true" />{t.unify}
            {#if d.names.length}<span class="pill">{wb.number(d.names.length)}</span>{/if}
          </button>
          {#if d.selection.size > 0}
            <button type="button" class="btn btn-sm btn-secondary" aria-pressed={mode === 'retranslate'} disabled={!!d.busy || job.is_mock}
              onclick={() => toggleTool('retranslate')}><RefreshCw size={14} aria-hidden="true" />{wb.text.retranslate}</button>
            <button type="button" class="btn btn-sm btn-primary" disabled={!!d.busy || !picked.approvable} onclick={approve}>
              <Check size={14} aria-hidden="true" />{wb.text.approve}
            </button>
            <button type="button" class="icon-control quiet end" title={wb.text.clear} aria-label={wb.text.clear} disabled={!!d.busy}
              onclick={() => { d?.selection.clear(); closeTool(); }}><X size={16} /></button>
          {:else}
            {#if d.lastBatch}
              <button type="button" class="btn btn-sm btn-ghost end" disabled={!!d.busy}
                onclick={() => { if (d?.lastBatch) { closeTool(); void d.undo(d.lastBatch.id); } }}>
                <Undo2 size={14} aria-hidden="true" />{wb.text.undo} <kbd class="kbd">Ctrl+Z</kbd>
              </button>
            {/if}
            <button type="button" class={['icon-control quiet', { end: !d.lastBatch }]} title={wb.text.refresh} aria-label={wb.text.refresh}
              disabled={!!d.busy} onclick={() => { closeTool(); void d?.reload(); }}>
              <RefreshCw size={16} />
            </button>
          {/if}
        </div>
      {/if}

      {#if d.busy && d.busy !== 'retranslate'}
        <p class="fact-line" role="status">{d.busy === 'load' ? wb.text.reviewBusy : wb.text.workingChanges}</p>
      {/if}

      {#if deskTab === 'pictures'}
        <ReviewPictures {wb} {d} {job} />
      {:else if deskTab === 'map'}
        <ReviewMapScenes {wb} {d} {job} />
      {:else}
        <div class="review-panes">
        <!-- Main left pane: guided focus triage OR paginated grouped table -->
        <div class="review-main">
          {#if mode || d.draft}
            <div class="plate batch-wrap">
              {#key mode}<ReviewBatchTools {wb} {d} {job} {mode} close={closeTool} {edit} />{/key}
            </div>
          {/if}

          {#if deskTab === 'focus'}
            <ReviewFocus
              {wb}
              {d}
              {job}
              rows={attentionRows}
              allRows={d.rows}
              onFocusRow={(r) => (triageRow = r)}
              onOpenTable={() => { pickedTab = true; deskTab = 'lines'; }}
            />
          {:else}
            <div class="review-table-card">
              {#if visible.length > 0}
                <ReviewTable
                  {wb}
                  {d}
                  {job}
                  rows={visible}
                  allRows={d.rows}
                  focusedKey={visible[focusIdx] ? rowKey(visible[focusIdx]!.id) : null}
                  mapMode={Boolean(job.is_map)}
                  onFocusRow={(idx) => (focusIdx = idx)}
                />
              {:else}
                <p class="empty-msg">{wb.text.reviewEmpty}</p>
              {/if}

              <footer class="review-pager">
                <span>
                  {fmt(f.pageInfo, {
                    from: refinedRows.length ? wb.number(current * size + 1) : '0',
                    to: wb.number(Math.min(refinedRows.length, (current + 1) * size)),
                    total: wb.number(refinedRows.length),
                  })}
                  {#if d.receipt} · {d.receipt.undone ? wb.text.undone : wb.text.saved} ({wb.number(d.receipt.rows)}){/if}
                </span>
                {#if pages > 1}
                  <div class="pager-btns">
                    <button type="button" class="btn btn-sm btn-secondary" aria-label={wb.text.previous} disabled={current === 0}
                      onclick={() => { page = current - 1; focusIdx = 0; }}>
                      <ChevronLeft size={15} />
                    </button>
                    <span>{wb.number(current + 1)} / {wb.number(pages)}</span>
                    <button type="button" class="btn btn-sm btn-secondary" aria-label={wb.text.next} disabled={current >= pages - 1}
                      onclick={() => { page = current + 1; focusIdx = 0; }}>
                      <ChevronRight size={15} />
                    </button>
                  </div>
                {/if}
              </footer>
            </div>
          {/if}
        </div>

        <!-- Right utility panel: Terms beside open row, Reviewer Fixes bulk keep/reject, Batch History with Undo -->
        <aside class="plate side-panel" aria-label={f.revSideTerms}>
          <div class="side-tabs" role="tablist">
            <button type="button" role="tab" aria-selected={sideTab === 'terms'} class={['side-tab', { 'is-active': sideTab === 'terms' }]}
              onclick={() => (sideTab = 'terms')}>
              {f.revSideTerms} {#if jobTerms.length}<span class="tab-num">{wb.number(jobTerms.length)}</span>{/if}
            </button>
            <button type="button" role="tab" aria-selected={sideTab === 'fixes'} class={['side-tab', { 'is-active': sideTab === 'fixes' }]}
              onclick={() => (sideTab = 'fixes')}>
              {f.revSideFixes} {#if fixCount}<span class="tab-num">{wb.number(fixCount)}</span>{/if}
            </button>
            <button type="button" role="tab" aria-selected={sideTab === 'history'} class={['side-tab', { 'is-active': sideTab === 'history' }]}
              onclick={() => (sideTab = 'history')}>
              <History size={14} aria-hidden="true" />{f.revSideHistory} {#if d.batches.length}<span class="tab-num">{wb.number(d.batches.length)}</span>{/if}
            </button>
          </div>

          <div class="side-body">
            {#if sideTab === 'terms'}
              {#if jobTerms.length > 0}
                <label class="search-field side-search">
                  <Search size={14} aria-hidden="true" />
                  <input type="search" bind:value={termQuery} placeholder={t.searchTerms} aria-label={t.searchTerms} />
                </label>
              {/if}

              {#if termsError}
                <p class="danger-text fact-line">{termsError}</p>
              {:else if focusedRow && matchedTerms.matched.length > 0}
                <div class="term-section">
                  <h3 class="term-sub">{f.revMatchedTerms}</h3>
                  <ul class="term-list">
                    {#each matchedTerms.matched as term (term.source + term.target)}
                      <li><strong class="name-original">{term.source}</strong><span>{term.target}</span></li>
                    {/each}
                  </ul>
                </div>
              {/if}

              {#if matchedTerms.rest.length > 0}
                <div class="term-section">
                  <h3 class="term-sub">{t.glossary}</h3>
                  <ul class="term-list">
                    {#each matchedTerms.rest as term (term.source + term.target + term.key_scope.join(','))}
                      <li><strong class="name-original">{term.source}</strong><span>{term.target}</span></li>
                    {/each}
                  </ul>
                </div>
              {:else if termsLoaded && !termsError && !matchedTerms.matched.length}
                <p class="fact-line">{t.noTerms}</p>
              {/if}

            {:else if sideTab === 'fixes'}
              {#if d}<ReviewFixes {wb} desk={d} open={edit} />{/if}

            {:else}
              {#if d.batches.length > 0}
                <ul class="history-list">
                  {#each d.batches.toReversed() as b (b.id)}
                    <li class="history-item">
                      <div>
                        <strong>#{wb.number(b.id)}</strong>
                        <span class="fact-line">{rowCount(b.rows)}</span>
                      </div>
                      {#if b.undone}
                        <span class="pill">{wb.text.undone}</span>
                      {:else}
                        <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy}
                          onclick={() => { closeTool(); void d?.undo(b.id); }}>
                          <Undo2 size={14} aria-hidden="true" />{wb.text.undo}
                        </button>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="fact-line">{wb.text.noBatches}</p>
              {/if}
            {/if}
          </div>
        </aside>
        </div>
      {/if}
    {:else}
      <div class="plate plate-pad loading-state">
        {#if d.busy}
          <span role="status">{wb.text.reviewBusy}</span>
        {:else}
          <button type="button" class="btn btn-secondary" onclick={() => void d?.reload()}>
            <RefreshCw size={15} aria-hidden="true" />{wb.text.refresh}
          </button>
        {/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .review-shell { display: flex; flex-direction: column; gap: 14px; width: 100%; }
  .review-head { display: flex; flex-wrap: wrap; align-items: flex-end; justify-content: space-between; gap: 12px 16px; }
  .review-head-left { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .review-toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .chip-num { font-size: var(--fs-xs); color: var(--fg-muted); }
  .search-field {
    display: flex;
    align-items: center;
    gap: 8px;
    flex: 1 1 200px;
    min-width: 140px;
    min-height: 40px;
    padding: 0 12px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--fg-muted);
  }
  .search-field:focus-within { border-color: var(--cream); }
  .search-field input { min-width: 0; width: 100%; min-height: 38px; background: transparent; color: var(--fg); font-size: var(--fs-sm); outline: none; }

  .review-bulk-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius-card);
    background: var(--surface);
    border: 1px solid var(--line-soft);
  }
  .review-bulk-bar.has-sel { background: var(--cream-soft); border-color: color-mix(in srgb, var(--cream) 45%, var(--line)); }
  .sel-count { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-sm); color: var(--fg); padding-inline: 4px; }
  .end { margin-inline-start: auto; }

  .review-panes { display: grid; grid-template-columns: minmax(0, 1.55fr) minmax(290px, 0.95fr); gap: 16px; align-items: start; }
  .review-main { display: flex; flex-direction: column; gap: 12px; min-width: 0; }
  .batch-wrap { overflow: hidden; }
  .review-table-card { background: var(--surface); border: 1px solid var(--line-soft); border-radius: var(--radius-stage); overflow: hidden; }
  .empty-msg { padding: 32px 20px; text-align: center; color: var(--fg-muted); font-size: var(--fs-sm); }

  .review-pager {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 16px;
    border-top: 1px solid var(--line-soft);
    background: var(--bg-deep);
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    font-variant-numeric: tabular-nums;
  }
  .pager-btns { display: inline-flex; align-items: center; gap: 8px; }

  .side-panel { overflow: hidden; display: flex; flex-direction: column; }
  .side-tabs { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); border-bottom: 1px solid var(--line-soft); background: var(--bg-deep); }
  .side-tab {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 5px;
    min-height: 44px;
    padding: 0 8px;
    font-size: var(--fs-xs);
    font-weight: 600;
    color: var(--fg-muted);
    border-bottom: 2px solid transparent;
  }
  .side-tab:hover { color: var(--fg); }
  .side-tab.is-active { color: var(--fg); border-bottom-color: var(--cream); background: var(--surface); }
  .tab-num { font-variant-numeric: tabular-nums; color: var(--fg-subtle); }
  .side-body { padding: 14px; display: flex; flex-direction: column; gap: 14px; max-height: 70vh; overflow-y: auto; }
  .side-search { flex: none; background: var(--bg-deep); }
  .term-section { display: flex; flex-direction: column; gap: 8px; }
  .term-sub { margin: 0; font-size: var(--fs-xs); font-weight: 650; color: var(--fg-muted); }
  .term-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; border: 1px solid var(--line-soft); border-radius: var(--radius-card); overflow: hidden; }
  .term-list li { display: flex; align-items: baseline; justify-content: space-between; gap: 10px; padding: 8px 12px; font-size: var(--fs-xs); border-top: 1px solid var(--line-soft); }
  .term-list li:first-child { border-top: none; }
  .term-list strong { color: var(--fg); font-weight: 600; }
  .term-list span { color: var(--cream); text-align: end; }
  .history-list { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 8px; }
  .history-item { display: flex; align-items: center; justify-content: space-between; gap: 10px; padding: 10px 12px; border: 1px solid var(--line-soft); border-radius: var(--radius-card); background: var(--bg-deep); }
  .loading-state { display: flex; align-items: center; justify-content: center; padding: 36px; color: var(--fg-muted); }

  @media (max-width: 960px) {
    .review-panes { grid-template-columns: minmax(0, 1fr); }
    .side-body { max-height: none; }
  }
</style>
