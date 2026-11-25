<script lang="ts">
  import { Check, ChevronLeft, ChevronRight, FileText, History, Pencil, RefreshCw, Search, Undo2 } from '@lucide/svelte';
  import { onMount, tick } from 'svelte';
  import { SvelteMap, SvelteSet } from 'svelte/reactivity';
  import Notice from './Notice.svelte';
  import Window from './Window.svelte';
  import { errorDetail, rowKey, type Job, type ReviewBatch, type ReviewFilter, type ReviewPreview, type ReviewRow, type RowId } from './ipc';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  const filters: (ReviewFilter | 'reviewed')[] = ['all', 'failed', 'warning', 'pending', 'reviewed'];
  const pageSize = 40;
  const id = $props.id();
  let showHistory = $state(false);
  let receipt = $state.raw<ReviewBatch | null>(null);
  let filter = $state<ReviewFilter | 'reviewed'>('all');
  let nativeFilter = $derived(filter === 'reviewed' ? 'all' : filter);
  let query = $state('');
  let rows = $state.raw<ReviewRow[]>([]);
  let batches = $state.raw<ReviewBatch[]>([]);
  let page = $state(0);
  let loading = $state(true);
  let operation = $state(false);
  let problem = $state<string | null>(null);
  let replacing = $state(false);
  let find = $state('');
  let replacement = $state('');
  let selectionOnly = $state(false);
  let editing = $state<string | null>(null);
  let edited = $state('');
  let requestingRetranslate = $state(false);
  let preview = $state.raw<ReviewPreview | null>(null);
  let previewScope = $state.raw<Set<string> | null>(null);
  let previewPage = $state(0);
  const selection = new SvelteMap<string, ReviewRow>();
  const chosen = new SvelteSet<string>();

  let needle = $derived(query.trim().toLocaleLowerCase());
  let counts = $derived.by(() => {
    const values = { all: rows.length, failed: 0, warning: 0, pending: 0, reviewed: 0 };
    for (const row of rows) {
      if (row.reviewed) values.reviewed++;
      if (row.status === 'failed' || row.status === 'warning' || row.status === 'pending') values[row.status]++;
    }
    return values;
  });
  let filtered = $derived(rows.filter((row) => (filter === 'all' || (filter === 'reviewed' ? row.reviewed : row.status === filter)) && (!needle ||
    row.id.key.toLocaleLowerCase().includes(needle) || row.id.file.toLocaleLowerCase().includes(needle) ||
    row.source_text.toLocaleLowerCase().includes(needle) || row.translated_text?.toLocaleLowerCase().includes(needle))));
  let pageCount = $derived(Math.max(1, Math.ceil(filtered.length / pageSize)));
  let currentRows = $derived(filtered.slice(page * pageSize, (page + 1) * pageSize));
  let groups = $derived.by(() => {
    const parts = new Map<string, ReviewRow[]>();
    for (const row of currentRows) {
      const group = parts.get(row.id.file);
      if (group) group.push(row);
      else parts.set(row.id.file, [row]);
    }
    return parts;
  });
  let currentSelected = $derived(currentRows.length > 0 && currentRows.every((row) => selection.has(rowKey(row.id))));
  let changes = $derived(preview?.changes.filter((change) => !previewScope || previewScope.has(rowKey(change.id))) ?? []);
  let previewCount = $derived(Math.max(1, Math.ceil(changes.length / pageSize)));
  let approvable = $derived([...selection.values()].some((row) => row.translated_text !== null));

  async function load() {
    loading = true;
    problem = null;
    try {
      const id = job.id;
      // Both commands take an exclusive lease on this job.
      rows = await wb.client.call('review_rows', { id, filter: 'all' });
      batches = await wb.client.call('review_batches', { id });
      page = Math.min(page, Math.max(0, pageCount - 1));
    } catch (error) {
      rows = [];
      batches = [];
      problem = errorDetail(error);
    } finally { loading = false; }
  }

  onMount(() => { void load(); });

  function clearPreview() {
    preview = null;
    previewScope = null;
    chosen.clear();
    previewPage = 0;
  }

  function setFilter(next: typeof filter) {
    if (next === filter) return;
    filter = next;
    page = 0;
    selection.clear();
    editing = null;
    replacing = false;
    clearPreview();
  }

  function select(row: ReviewRow, checked: boolean) {
    const key = rowKey(row.id);
    if (checked) selection.set(key, row);
    else selection.delete(key);
    if (preview) clearPreview();
  }

  function compare(next: ReviewPreview, scope: Set<string> | null = null) {
    clearPreview();
    previewScope = scope;
    preview = next;
    for (const change of next.changes) {
      const key = rowKey(change.id);
      if ((!scope || scope.has(key)) && !change.issues.some((issue) => issue.blocking)) chosen.add(key);
    }
    void focusControl('preview');
  }

  async function focusControl(control: string) {
    await tick();
    document.getElementById(`${id}-${control}`)?.focus();
  }

  async function change(fn: () => Promise<void>) {
    if (operation || loading) return;
    operation = true;
    problem = null;
    try { await fn(); }
    catch (error) { problem = errorDetail(error); }
    finally { operation = false; }
  }

  function replace() {
    const scope = selectionOnly ? new Set(selection.keys())
      : (filter === 'reviewed' || needle) ? new Set(filtered.map((row) => rowKey(row.id))) : null;
    void change(async () => compare(await wb.client.call('review_replace', { id: job.id, filter: nativeFilter, find, replacement }), scope));
  }

  function manual(edits: { id: RowId; text: string }[]) {
    void change(async () => {
      compare(await wb.client.call('review_edit', { id: job.id, edits }));
      editing = null;
    });
  }

  async function retranslate() {
    if (operation || loading) return;
    const rows = [...selection.values()].map(({ id }) => id);
    await change(async () => compare(await wb.client.call('review_retranslate', { id: job.id, rows })));
    requestingRetranslate = false;
  }

  function apply() {
    const draft = preview;
    if (!draft) return;
    const rows = changes.filter(({ id }) => chosen.has(rowKey(id))).map(({ id }) => id);
    if (!rows.length) return;
    void change(async () => {
      receipt = await wb.client.call('review_commit', { id: job.id, preview: draft, rows });
      clearPreview();
      selection.clear();
      replacing = false;
      await load();
      void focusControl('receipt');
    });
  }

  function undo(batch: number) {
    void change(async () => {
      receipt = await wb.client.call('review_undo', { id: job.id, batch });
      clearPreview();
      selection.clear();
      editing = null;
      await load();
      void focusControl('receipt');
    });
  }
</script>

<section class="review stack" aria-label={wb.text.review} aria-busy={loading || operation}>
  <div class="filters actions">
    {#each filters as key (key)}
      <button type="button" class="control filter" aria-pressed={filter === key} disabled={loading || operation}
        aria-label={wb.text[key]} onclick={() => setFilter(key)}>{wb.text[key]}{#if !loading}<span class="count">{wb.number(counts[key])}</span>{/if}</button>
    {/each}
    <label class="review-search">
      <Search size={14} strokeWidth={1.5} aria-hidden="true" />
      <input type="search" class="field" aria-label={wb.text.reviewSearch} placeholder={wb.text.reviewSearch}
        bind:value={query} disabled={operation} oninput={() => { page = 0; editing = null; clearPreview(); }} />
    </label>
    <button type="button" class="icon-control quiet" aria-label={wb.text.refresh} title={wb.text.refresh}
      disabled={loading || operation} onclick={() => { clearPreview(); selection.clear(); editing = null; void load(); }}><RefreshCw size={15} strokeWidth={1.5} /></button>
  </div>

  {#if problem}<Notice text={wb.text} notice={{ title: 'error', detail: problem }} dismiss={() => (problem = null)} />{/if}
  {#if loading}<p class="factline" role="status">{wb.text.reviewBusy}</p>{/if}
  {#if operation && !loading}<p class="factline" role="status">{wb.text.workingChanges}</p>{/if}

  {#if !loading}
    <div class={['actions bulk', { 'has-selection': selection.size > 0 }]}>
      {#if currentRows.length}
        <label class="check-label" title={wb.text.selectShown}>
          <input type="checkbox" aria-label={wb.text.selectShown} checked={currentSelected}
            indeterminate={!currentSelected && currentRows.some((row) => selection.has(rowKey(row.id)))} disabled={operation}
            onchange={(event) => { const checked = event.currentTarget.checked; for (const row of currentRows) select(row, checked); }} />
          <span aria-live="polite">{selection.size ? wb.text.selected : wb.text.strings} <b>{wb.number(selection.size || filtered.length)}</b></span>
        </label>
      {:else if selection.size}
        <span class="factline" role="status">{wb.text.selected} <strong>{wb.number(selection.size)}</strong></span>
      {/if}
      <button type="button" class="control" aria-expanded={replacing} disabled={operation || !rows.length}
        onclick={() => { replacing = !replacing; selectionOnly = selection.size > 0; editing = null; clearPreview(); if (replacing) void focusControl('find'); }}>{wb.text.replace}</button>
      {#if selection.size}
        <button type="button" class="control" disabled={operation} onclick={() => (requestingRetranslate = true)}>{wb.text.retranslate}</button>
        {#if approvable}
          <button type="button" class="control" disabled={operation} onclick={() => manual([...selection.values()].flatMap((row) =>
            row.translated_text === null ? [] : [{ id: row.id, text: row.translated_text }]))}>{wb.text.approve}</button>
        {/if}
        <button type="button" class="control quiet" disabled={operation} onclick={() => { selection.clear(); selectionOnly = false; clearPreview(); }}>{wb.text.clear}</button>
      {/if}
      <button type="button" class="control quiet history-toggle" aria-expanded={showHistory} onclick={() => (showHistory = !showHistory)}>
        <History size={14} strokeWidth={1.5} />{wb.text.history} <span class="count">{wb.number(batches.length)}</span>
      </button>
    </div>
    {#if receipt}
      <div class="receipt actions">
        <span id={`${id}-receipt`} tabindex="-1" role="status"><Check size={14} aria-hidden="true" />{receipt.undone ? wb.text.undone : wb.text.saved} · {wb.text.strings} {wb.number(receipt.rows)}</span>
        {#if !receipt.undone && !showHistory}
          <button class="control quiet" type="button" disabled={operation} onclick={() => receipt && undo(receipt.id)}><Undo2 size={14} strokeWidth={1.5} />{wb.text.undo}</button>
        {/if}
      </div>
    {/if}
    {#if showHistory}
      <div class="history-list detail-text">
        {#if batches.length}
          <ul>{#each batches.toReversed() as batch (batch.id)}
            <li class="actions justify-between">
              <span class="mono">#{wb.number(batch.id)} · {wb.text.strings} {wb.number(batch.rows)}</span>
              {#if batch.undone}<span>{wb.text.undone}</span>
              {:else}<button class="control quiet" type="button" disabled={operation} onclick={() => undo(batch.id)}><Undo2 size={14} strokeWidth={1.5} />{wb.text.undo}</button>{/if}
            </li>
          {/each}</ul>
        {:else}<p>{wb.text.noBatches}</p>{/if}
      </div>
    {/if}
    {#if replacing}
      <div class="replace-tools">
        <div class="diff-grid">
          <label class="field-label">{wb.text.find}<input id={`${id}-find`} class="field" bind:value={find} disabled={operation} oninput={clearPreview} /></label>
          <label class="field-label">{wb.text.replacement}<input class="field" bind:value={replacement} disabled={operation} oninput={clearPreview} /></label>
        </div>
        <div class="actions justify-between">
          {#if selection.size || selectionOnly}
            <label class="check-label"><input type="checkbox" bind:checked={selectionOnly} disabled={operation} onchange={clearPreview} />{wb.text.selectedOnly}</label>
          {/if}
          <button class="control" type="button" disabled={operation || !find.length || (selectionOnly && !selection.size)} onclick={replace}>{wb.text.preview}</button>
        </div>
      </div>
    {/if}

    {#if preview}
      <section class="preview-section stack" aria-label={wb.text.preview}>
        <div class="actions justify-between">
          <h3 id={`${id}-preview`} tabindex="-1" class="font-semibold">{wb.text.preview} · <span class="tabular">{wb.number(changes.length)}</span></h3>
          <button type="button" class="control quiet" disabled={operation} onclick={clearPreview}>{wb.text.close}</button>
        </div>
        {#if preview.failures.length}
          <details class="detail-text">
            <summary class="danger-text">{wb.text.failed} · {wb.number(preview.failures.length)}</summary>
            <ul>{#each preview.failures as failure (rowKey(failure.id))}
              <li class="preview-row"><p class="mono">{failure.id.file} · {failure.id.key}</p><pre class="raw-error mono">{failure.errors.join('\n')}</pre></li>
            {/each}</ul>
          </details>
        {/if}
        {#if changes.length}
          <ul class="preview-list pane-scroll">
            {#each changes.slice(previewPage * pageSize, (previewPage + 1) * pageSize) as record (rowKey(record.id))}
              {@const key = rowKey(record.id)}
              {@const blocked = record.issues.some((issue) => issue.blocking)}
              <li class="preview-row">
                <label class="check-label mono">
                  <input type="checkbox" checked={chosen.has(key)} disabled={operation || blocked}
                    onchange={(event) => event.currentTarget.checked ? chosen.add(key) : chosen.delete(key)} />
                  {record.id.file} · {record.id.key}
                </label>
                <div class="diff-grid">
                  <div class="diff before"><span class="subtle text-xs">{wb.text.before}</span><p>{record.before ?? '—'}</p></div>
                  <div class="diff after"><span class="subtle text-xs">{wb.text.after}</span><p>{record.after}</p></div>
                </div>
                {#if record.issues.length}
                  <details class="detail-text">
                    <summary class={blocked ? 'danger-text' : 'warning-text'}>{blocked ? wb.text.cannotApply : `${wb.text.warning} · ${wb.number(record.issues.length)}`}</summary>
                    <ul class="list-disc pl-4">{#each record.issues as issue, index (`${issue.code}-${index}`)}<li>{issue.message}</li>{/each}</ul>
                  </details>
                {/if}
              </li>
            {/each}
          </ul>
          <div class="actions justify-between">
            {@render pages(previewPage, previewCount, (next) => (previewPage = next))}
            <button class="control primary" type="button" disabled={operation || !chosen.size} onclick={apply}>
              <Check size={15} strokeWidth={1.5} />{wb.text.apply} · {wb.number(chosen.size)}
            </button>
          </div>
        {:else}
          <p class="factline">{wb.text.noChanges}</p>
        {/if}
      </section>
    {/if}

    {#if currentRows.length}
      <div class="table-scroll">
        <table>
          <thead>
            <tr><th scope="col"><span class="sr-only">{wb.text.selected}</span></th><th scope="col">{wb.text.source} · {job.source}</th><th scope="col">{wb.text.target} · {job.target}</th></tr>
          </thead>
          {#each groups as [file, items] (file)}
            <tbody>
              <tr class="group-heading"><th scope="rowgroup" colspan="3"><div class="file-heading">
                <FileText size={14} strokeWidth={1.5} aria-hidden="true" /><span class="mono">{file}</span>
              </div></th></tr>
              {#each items as row (rowKey(row.id))}
                {@const key = rowKey(row.id)}
                <tr class={{ selected: selection.has(key) }}>
                  <td><input type="checkbox" aria-label={`${wb.text.selected} · ${row.id.key}`}
                    checked={selection.has(key)} disabled={operation} onchange={(event) => select(row, event.currentTarget.checked)} /></td>
                  <td>
                    <p class="mono subtle text-xs">{row.id.key}</p>
                    <p class="row-copy" lang={job.source.replaceAll('_', '-')}>{row.source_text}</p>
                  </td>
                  <td>
                    {#if editing === key}
                      <label class="field-label">
                        <span class="sr-only">{wb.text.edit} · {row.id.key}</span>
                        <textarea id={`${id}-editing`} class="field w-full" rows="3" bind:value={edited} disabled={operation} lang={job.target.replaceAll('_', '-')}></textarea>
                      </label>
                      <div class="actions mt-2">
                        <button type="button" class="control" disabled={operation} onclick={() => manual([{ id: row.id, text: edited }])}>{wb.text.preview}</button>
                        <button type="button" class="control quiet" onclick={() => (editing = null)}>{wb.text.cancel}</button>
                      </div>
                    {:else}
                      <div class="flex items-start justify-between gap-2">
                        <p class="row-copy min-w-0" lang={job.target.replaceAll('_', '-')}>{row.translated_text ?? '—'}</p>
                        <button class="icon-control quiet edit-control" type="button" title={wb.text.edit}
                          aria-label={`${wb.text.edit} · ${row.id.key}`} disabled={operation}
                          onclick={() => { editing = key; edited = row.translated_text ?? ''; replacing = false; clearPreview(); void focusControl('editing'); }}><Pencil size={14} strokeWidth={1.5} /></button>
                      </div>
                    {/if}
                    <div class="actions gap-1 mt-1">
                      <span class={['badge', { bad: row.status === 'failed', warn: row.status === 'warning' }]}>{wb.text[row.status]}</span>
                      {#if row.reviewed}<span class="badge good">{wb.text.reviewed}</span>{/if}
                    </div>
                    {#if row.errors.length}
                      <details class="detail-text mt-1"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{row.errors.join('\n')}</pre></details>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          {/each}
        </table>
      </div>
      {@render pages(page, pageCount, (next) => { page = next; editing = null; })}
    {:else}
      <p class="factline">{wb.text.reviewEmpty}</p>
    {/if}

  {/if}
</section>

{#snippet pages(current: number, total: number, go: (page: number) => void)}
  {#if total > 1}
    <div class="actions" aria-label={`${wb.number(current + 1)} / ${wb.number(total)}`}>
      <button class="icon-control quiet" type="button" aria-label={wb.text.previous} disabled={current === 0} onclick={() => go(current - 1)}><ChevronLeft size={16} strokeWidth={1.5} /></button>
      <span class="tabular factline">{wb.number(current + 1)} / {wb.number(total)}</span>
      <button class="icon-control quiet" type="button" aria-label={wb.text.next} disabled={current + 1 === total} onclick={() => go(current + 1)}><ChevronRight size={16} strokeWidth={1.5} /></button>
    </div>
  {/if}
{/snippet}

{#if requestingRetranslate}
  <Window title={wb.text.retranslate} subtitle={jobName(job)} closeLabel={wb.text.close} locked={operation}
    close={() => (requestingRetranslate = false)}>
    <div class="stack">
      <p class="factline">{wb.text.selected} <strong>{wb.number(selection.size)}</strong> · <span class="mono">{wb.settings?.review_model || job.model}</span> · {wb.text.noEstimate}</p>
      <p>{wb.text.spendNotice}</p>
      {#if operation}<p class="factline" role="status">{wb.text.workingChanges}</p>{/if}
      <div class="actions justify-end"><button class="control" type="button" disabled={operation} onclick={() => (requestingRetranslate = false)}>{wb.text.cancel}</button>
        <button class="control primary" type="button" disabled={operation} onclick={retranslate}>{wb.text.retranslate}</button></div>
    </div>
  </Window>
{/if}

<style>
  .review { gap: 0; min-width: 0; }
  .review :is(button, input, textarea, summary, [tabindex='-1']):focus-visible { outline: 2px solid var(--cream); outline-offset: 1px; }
  .filters, .bulk { gap: 4px; padding-block: 6px; border-bottom: 1px solid var(--line); }
  .filters .control, .bulk .control { min-height: 28px; padding: 3px 7px; font-size: var(--text-xs); }
  .filter { color: var(--fg-2); background: transparent; }
  .filter[aria-pressed='true'] { background: var(--cream); border-color: var(--cream); color: var(--on-cream); }
  .count { font-size: var(--text-xs); font-variant-numeric: tabular-nums; font-weight: 450; }
  .bulk .check-label { align-items: center; gap: 6px; padding: 4px 8px; font-size: var(--text-xs); }
  .bulk .check-label input { margin: 0; }
  .bulk b { font-variant-numeric: tabular-nums; }
  .has-selection, tr.selected td { background: color-mix(in srgb, var(--cream) 9%, var(--surface)); }
  .history-toggle { margin-inline-start: auto; }
  .receipt { padding: 6px 8px; border-bottom: 1px solid var(--line-soft); font-size: var(--text-xs); }
  .receipt span { display: inline-flex; align-items: center; gap: 6px; color: var(--ok); }
  .history-list, .replace-tools, .preview-section { padding: 10px 8px; border-bottom: 1px solid var(--line); }
  .history-list li + li { border-top: 1px solid var(--line-soft); }
  .replace-tools { display: flex; align-items: end; flex-wrap: wrap; gap: 8px; }
  .replace-tools .diff-grid { flex: 1 1 240px; }
  .replace-tools .field-label, .replace-tools .field { min-width: 0; }
  .preview-list { max-height: min(40vh, 360px); }
  .review-search { position: relative; display: flex; align-items: center; flex: 1 1 160px; min-width: 120px; }
  .review-search :global(svg) { position: absolute; left: 8px; color: var(--fg-muted); pointer-events: none; }
  .review-search input { width: 100%; min-height: 28px; padding: 3px 8px 3px 28px; font-size: var(--text-xs); }
  .diff-grid { display: grid; grid-template-columns: repeat(2, minmax(0,1fr)); gap: 8px; }
  .diff { padding: 6px 8px; border-radius: var(--radius-control); white-space: pre-wrap; overflow-wrap: anywhere; }
  .before { background: var(--danger-soft); }
  .after { background: var(--sage-soft); }
  .preview-row { display: grid; gap: 4px; padding-block: 8px; border-top: 1px solid var(--line); }
  .table-scroll { min-width: 0; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; }
  th, td { padding: 8px; border-bottom: 1px solid var(--line); text-align: start; vertical-align: top; }
  th { font-size: var(--text-xs); color: var(--fg-2); }
  thead th { font-weight: 500; color: var(--fg-muted); }
  th:first-child { width: 32px; }
  .group-heading th { background: var(--bg-deep); font-weight: 500; padding-block: 6px; }
  .file-heading { display: flex; align-items: center; gap: 8px; }
  .file-heading :global(svg) { flex-shrink: 0; color: var(--fg-subtle); }
  td { border-color: var(--line-soft); }
  tr.selected td:first-child { box-shadow: inset 2px 0 var(--cream); }
  .review input[type='checkbox'] { accent-color: var(--cream); }
  .edit-control { width: 24px; min-height: 24px; }
  .row-copy { white-space: pre-wrap; overflow-wrap: anywhere; line-height: var(--leading-body); }
  .review > .factline { padding: 12px 4px; }
</style>
