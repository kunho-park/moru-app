<script lang="ts">
  import { Check, ChevronLeft, ChevronRight, CircleAlert, CircleX, Pencil, RefreshCw, SkipForward, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { copy as baseCopy } from './copy';
  import { flowCopy, fmt } from './flowCopy';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { mapList } from './mapCopy';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import RetranslatePrice from './RetranslatePrice.svelte';
  import ReviewLook from './ReviewLook.svelte';
  import { reviewCopy } from './reviewCopy';
  import { placeRowIndex, rowLook } from './reviewLook';
  import { overflowSummaryFor } from './mapLooks';
  import { leftByKey, pictureIdOf, pictureLeftReason } from './mapPictures';
  import { blocked, changeMessages, issueLines, placeholderParts, shownText } from './reviewText';
  import type { WorkbenchState } from './state.svelte';

  let {
    wb,
    d,
    job,
    rows,
    allRows,
    onFocusRow,
    onOpenTable,
  }: {
    wb: WorkbenchState;
    d: ReviewDesk;
    job: Job;
    rows: ReviewRow[];
    allRows: ReviewRow[];
    onFocusRow?: (row: ReviewRow | null) => void;
    onOpenTable: () => void;
  } = $props();

  let t = $derived(reviewCopy(wb.locale));
  let f = $derived(flowCopy(wb.locale));
  let base = $derived(baseCopy(wb.locale));
  let num = $derived(new Intl.NumberFormat(wb.locale));

  let index = $state(0);
  let editing = $state(false);
  let draft = $state('');
  let blockReasons = $state<string[]>([]);
  let initialTotal = $state(0);

  $effect(() => {
    const count = rows.length;
    untrack(() => {
      if (count > initialTotal) initialTotal = count;
    });
  });

  let safeIndex = $derived(rows.length > 0 ? Math.min(index, rows.length - 1) : 0);
  let row = $derived(rows[safeIndex] ?? null);
  let rowIdKey = $derived(row ? rowKey(row.id) : null);

  $effect(() => {
    void rowIdKey;
    const current = untrack(() => row);
    untrack(() => {
      onFocusRow?.(current);
      editing = false;
      blockReasons = [];
      draft = current ? (shownText(current) ?? '') : '';
    });
  });

  let fileIndex = $derived.by(() => {
    const byFile = new Map<string, ReviewRow[]>();
    for (const r of allRows) {
      const list = byFile.get(r.id.file);
      if (list) list.push(r);
      else byFile.set(r.id.file, [r]);
    }
    return byFile;
  });

  let neighbours = $derived.by(() => {
    if (!row) return { prev: null as ReviewRow | null, next: null as ReviewRow | null };
    const list = fileIndex.get(row.id.file);
    if (!list) return { prev: null, next: null };
    const pic = pictureIdOf(row.id, d.places);
    const scope = pic ? list.filter((item) => pictureIdOf(item.id, d.places) === pic) : list;
    const idx = scope.findIndex((item) => rowKey(item.id) === rowIdKey);
    if (idx < 0) return { prev: null, next: null };
    return { prev: scope[idx - 1] ?? null, next: scope[idx + 1] ?? null };
  });

  let reasons = $derived(
    row ? issueLines(row.errors, t, row.source_text, wb.text[row.status]) : []
  );
  let liveTexts = $derived(
    row && editing && draft !== (shownText(row) ?? '')
      ? [{ file: row.id.file, key: row.id.key, text: draft }]
      : []
  );
  let look = $derived(rowLook(row, d, wb.locale, { isMap: Boolean(job.is_map), texts: liveTexts }));
  let gamePlace = $derived(look?.kind === 'game' ? look.entry?.data?.places[0] ?? null : null);
  let gameRowIdx = $derived(row ? placeRowIndex(gamePlace, row.id.file, row.id.key) : null);
  let lookOverflow = $derived(gamePlace ? overflowSummaryFor(gamePlace, wb.locale, gameRowIdx) : null);
  let pictureUndrawn = $derived(
    row && look?.kind === 'picture' ? leftByKey(look.entry?.data).get(row.id.key) ?? null : null
  );

  $effect(() => {
    const current = look;
    const texts = liveTexts;
    untrack(() => {
      if (current?.kind === 'picture') {
        void d.pictures.ensure(current.picture, current.revision);
      } else if (current?.kind === 'game') {
        void d.looks.ensure(current.file, current.key, current.revision, texts);
      }
    });
  });

  let canKeepAsIs = $derived(Boolean(row && row.status !== 'failed' && shownText(row) !== null));
  let doneCount = $derived(Math.max(0, initialTotal - rows.length));
  let progressPct = $derived(initialTotal > 0 ? Math.round((doneCount / initialTotal) * 100) : 100);

  function reveal(el: HTMLTextAreaElement) {
    el.focus({ preventScroll: true });
    el.setSelectionRange(el.value.length, el.value.length);
  }

  async function commitText(target: ReviewRow, text: string) {
    if (d.busy) return;
    blockReasons = [];
    let ready = false;
    await d.run('preview', async () => {
      const preview = await d.client.call('review_edit', { id: d.id, edits: [{ id: target.id, text }] });
      const change = preview.changes[0];
      if (!change) {
        blockReasons = preview.failures[0]?.errors ?? [wb.text.error];
        return;
      }
      if (blocked(change)) {
        blockReasons = changeMessages(change).map((msg) => issueLines([msg], t, target.source_text, msg)[0] ?? msg);
        return;
      }
      d.stage(preview);
      ready = true;
    });
    if (ready) {
      editing = false;
      await d.applyDraft();
    }
  }

  function keepAsIs() {
    if (!row || !canKeepAsIs) return;
    const text = shownText(row);
    if (text !== null) void commitText(row, text);
  }

  function startEdit() {
    if (!row) return;
    draft = shownText(row) ?? '';
    blockReasons = [];
    editing = true;
  }

  function skip(delta: number) {
    if (rows.length <= 1) return;
    index = (safeIndex + delta + rows.length) % rows.length;
  }

  function onKeydown(event: KeyboardEvent) {
    if (!row || d.busy || wb.dialog || event.defaultPrevented || event.isComposing || event.repeat) return;
    const el = event.target instanceof HTMLElement ? event.target : null;
    if (el?.closest('textarea,select,input,[contenteditable=true],dialog')) return;
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    // Enter presses the button or link that has the focus.
    if (event.key === 'Enter' && el?.closest('button,a,summary')) return;

    const k = event.key.toLowerCase();
    if (event.key === 'Escape' && editing) {
      event.preventDefault();
      editing = false;
      blockReasons = [];
    } else if (k === 'e' || event.key === 'Enter') {
      event.preventDefault();
      startEdit();
    } else if (k === 'k' && canKeepAsIs) {
      event.preventDefault();
      keepAsIs();
    } else if (k === 'r' && !job.is_mock) {
      event.preventDefault();
      void d.retranslate([row]);
    } else if (event.key === 'ArrowRight') {
      event.preventDefault();
      skip(1);
    } else if (event.key === 'ArrowLeft') {
      event.preventDefault();
      skip(-1);
    }
  }
</script>

<svelte:window onkeydown={onKeydown} />

{#if !row}
  <div class="plate plate-pad done-focus stage-enter">
    <div class="done-badge"><Check size={22} strokeWidth={2.3} aria-hidden="true" /></div>
    <h2 class="section-title">{f.revAllChecked}</h2>
    <p class="fact-line">{f.revAllCheckedSub}</p>
    <div class="action-bar">
      <button type="button" class="btn btn-secondary" onclick={onOpenTable}>{f.revTabTable}</button>
      {#if d.lastBatch}
        <button type="button" class="btn btn-ghost" disabled={!!d.busy} onclick={() => d.lastBatch && void d.undo(d.lastBatch.id)}>
          <Undo2 size={15} aria-hidden="true" />{wb.text.undo}
        </button>
      {/if}
    </div>
  </div>
{:else}
  <section class="plate focus-card stage-enter" aria-label={f.revTabFocus}>
    <!-- Progress & navigation header -->
    <header class="focus-head">
      <div class="focus-status">
        <span class={['pill', row.status === 'failed' ? 'pill-danger' : 'pill-warn']}>
          {fmt(f.revLeftCount, { n: num.format(rows.length) })}
        </span>
        <span class="focus-file truncate" title={row.id.file}>
          {look?.kind === 'picture' ? look.label : (d.places.get(row.id.file)?.name ?? mapList(row.id.file, wb.locale) ?? laneName(row.id.file, wb.locale))}
        </span>
      </div>
      <div class="focus-nav">
        <button type="button" class="icon-control quiet" aria-label={base.previous} disabled={rows.length <= 1 || !!d.busy}
          onclick={() => skip(-1)}>
          <ChevronLeft size={16} />
        </button>
        <span class="focus-pos">{num.format(safeIndex + 1)} / {num.format(rows.length)}</span>
        <button type="button" class="icon-control quiet" aria-label={base.next} disabled={rows.length <= 1 || !!d.busy}
          onclick={() => skip(1)}>
          <ChevronRight size={16} />
        </button>
      </div>
    </header>

    {#if initialTotal > 1}
      <div class="focus-bar"><div class="focus-bar-fill" style:width={`${progressPct}%`}></div></div>
    {/if}

    <div class="focus-body">
      <!-- Reason banner: plain words explaining why this row needs a look -->
      <div class={['notice-box reason-box', row.status === 'failed' ? 'is-danger' : 'is-warn']}>
        {#if row.status === 'failed'}
          <CircleX size={18} class="danger-text" aria-hidden="true" />
        {:else}
          <TriangleAlert size={18} class="warning-text" aria-hidden="true" />
        {/if}
        <div class="notice-box-body">
          {#each reasons as line, i (line + i)}
            <strong class="notice-box-title">{line}</strong>
          {/each}
          {#if row.errors.length > 0}
            <details class="raw-fold">
              <summary>{wb.text.raw}</summary>
              <pre class="mono">{row.errors.join('\n')}</pre>
            </details>
          {/if}
        </div>
      </div>

      <!-- Surrounding context -->
      {#if neighbours.prev}
        <div class="ctx-line">
          <span class="ctx-tag">{f.revPrevLine}</span>
          <span class="truncate">{shownText(neighbours.prev) ?? neighbours.prev.source_text}</span>
        </div>
      {/if}

      <div class={['focus-content', { 'has-look': Boolean(look) }]}>
        {#if look}
          <div class="focus-look-col">
            <ReviewLook
              {look}
              locale={wb.locale}
              maxHeight={340}
              deskBusy={!!d.busy}
              showLeftSummary={false}
              activeRow={gameRowIdx}
            />
          </div>
        {/if}

        <div class="focus-fields-col">
          {#if pictureUndrawn}
            <div class="notice-box is-warn reason-box" role="status">
              <TriangleAlert size={17} class="warning-text" aria-hidden="true" />
              <div class="notice-box-body">
                <strong class="notice-box-title">{t.pictureNotDrawn}</strong>
                <span class="notice-box-sub">{pictureLeftReason(pictureUndrawn, wb.locale)}</span>
              </div>
            </div>
          {/if}

          <!-- Source -->
          <div class="text-block">
            <div class="block-meta">
              <span class="block-label">{wb.text.source}</span>
              <code class="row-key mono" title={row.id.key}>{row.id.key}</code>
            </div>
            <p class="block-text is-src" lang={job.source.replaceAll('_', '-')}>
              {#each placeholderParts(row.source_text) as part, i (i)}
                {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
              {/each}
            </p>
          </div>

          <!-- Translation / inline edit -->
          <div class={['text-block is-dst', { 'is-overflow': Boolean(lookOverflow) }]}>
            <div class="block-meta">
              <span class="block-label">{wb.text.target}</span>
              {#if lookOverflow}
                <span class={['pill', lookOverflow.tone === 'danger' ? 'pill-danger' : 'pill-warn']}>
                  {lookOverflow.label}
                </span>
              {/if}
            </div>
            {#if editing}
              <textarea
                class="text-input focus-area"
                {@attach reveal}
                aria-label={`${wb.text.edit} · ${row.id.key}`}
                bind:value={draft}
                disabled={!!d.busy}
                rows="3"
                lang={job.target.replaceAll('_', '-')}
                onkeydown={(e) => {
                  if (e.key === 'Escape' && !e.isComposing) { e.preventDefault(); editing = false; blockReasons = []; }
                  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter' && !e.isComposing) { e.preventDefault(); void commitText(row, draft); }
                }}
              ></textarea>
            {:else}
              <p class="block-text" lang={job.target.replaceAll('_', '-')}>
                {#each placeholderParts(shownText(row) ?? '—') as part, i (i)}
                  {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
                {/each}
              </p>
            {/if}
          </div>

          {#if blockReasons.length > 0}
            <div class="notice-box is-danger" role="alert">
              <CircleAlert size={17} class="danger-text" aria-hidden="true" />
              <div class="notice-box-body">
                {#each blockReasons as msg (msg)}
                  <span class="notice-box-sub">{msg}</span>
                {/each}
              </div>
            </div>
          {/if}
        </div>
      </div>

      {#if neighbours.next}
        <div class="ctx-line">
          <span class="ctx-tag">{f.revNextLine}</span>
          <span class="truncate">{shownText(neighbours.next) ?? neighbours.next.source_text}</span>
        </div>
      {/if}
    </div>

    <!-- Action footer -->
    <footer class="focus-foot">
      {#if editing}
        <button type="button" class="btn btn-primary" disabled={!!d.busy} onclick={() => void commitText(row, draft)}>
          <Check size={16} aria-hidden="true" />{f.revSaveNext}
          <kbd class="kbd kbd-on-sage">Ctrl+↵</kbd>
        </button>
        <button type="button" class="btn btn-secondary" disabled={!!d.busy} onclick={() => { editing = false; blockReasons = []; }}>
          {base.cancel}
        </button>
        <button type="button" class="btn btn-ghost end" disabled={!!d.busy} onclick={() => void commitText(row, row.source_text)}>
          {t.keepSource}
        </button>
      {:else}
        <button type="button" class="btn btn-primary" disabled={!!d.busy} onclick={startEdit}>
          <Pencil size={15} aria-hidden="true" />{f.revEditLine}
          <kbd class="kbd kbd-on-sage">E</kbd>
        </button>
        {#if canKeepAsIs}
          <button type="button" class="btn btn-secondary" disabled={!!d.busy} onclick={keepAsIs}>
            <Check size={15} aria-hidden="true" />{f.revKeepAsIs}
            <kbd class="kbd">K</kbd>
          </button>
        {/if}
        {#if !job.is_mock}
          <button type="button" class="btn btn-ghost" disabled={!!d.busy} onclick={() => void d.retranslate([row])}>
            <RefreshCw size={14} aria-hidden="true" />{wb.text.retranslate}
          </button>
          <RetranslatePrice {wb} {d} rows={[row]} />
        {/if}
        {#if rows.length > 1}
          <button type="button" class="btn btn-ghost end" disabled={!!d.busy} onclick={() => skip(1)}>
            <SkipForward size={14} aria-hidden="true" />{f.revSkip}
          </button>
        {/if}
      {/if}
    </footer>
  </section>
{/if}

<style>
  .done-focus { display: flex; flex-direction: column; align-items: center; text-align: center; gap: 12px; padding: 40px 24px; }
  .done-badge { width: 48px; height: 48px; border-radius: var(--radius-full); background: var(--sage-soft); color: var(--ok); display: grid; place-items: center; }

  .focus-card { overflow: hidden; display: flex; flex-direction: column; }
  .focus-head { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 10px; padding: 12px 18px; background: var(--bg-deep); border-bottom: 1px solid var(--line-soft); }
  .focus-status { display: flex; align-items: center; gap: 10px; min-width: 0; flex: 1; }
  .focus-file { font-size: var(--fs-sm); font-weight: 600; color: var(--fg-2); }
  .focus-nav { display: inline-flex; align-items: center; gap: 4px; flex: none; }
  .focus-pos { font-size: var(--fs-xs); color: var(--fg-muted); font-variant-numeric: tabular-nums; min-width: 5.5ch; text-align: center; }

  .focus-bar { height: 3px; background: var(--surface-2); }
  .focus-bar-fill { height: 100%; background: var(--sage); transition: width 220ms var(--ease-ui); }

  .focus-body { padding: 18px 20px; display: flex; flex-direction: column; gap: 14px; }
  .reason-box { padding: 12px 14px; }
  .raw-fold { margin-top: 4px; font-size: var(--fs-xs); color: var(--fg-muted); }
  .raw-fold summary { cursor: pointer; min-height: 28px; display: inline-flex; align-items: center; }
  .raw-fold pre { margin: 4px 0 0; white-space: pre-wrap; color: var(--fg-2); font-size: var(--fs-xs); }

  .ctx-line { display: flex; align-items: center; gap: 10px; padding: 7px 12px; border-radius: var(--radius-control); background: var(--bg-deep); font-size: var(--fs-xs); color: var(--fg-subtle); }
  .ctx-tag { font-weight: 650; color: var(--fg-muted); flex: none; }

  .focus-content { display: flex; flex-direction: column; gap: 14px; }
  .focus-content.has-look { display: grid; grid-template-columns: minmax(0, 1.38fr) minmax(220px, 0.88fr); gap: 16px; align-items: start; }
  .focus-look-col, .focus-fields-col { display: flex; flex-direction: column; gap: 12px; min-width: 0; }

  .text-block { display: flex; flex-direction: column; gap: 6px; padding: 14px 16px; border-radius: var(--radius-card); background: var(--bg-deep); border: 1px solid var(--line-soft); }
  .text-block.is-dst { background: var(--bg); border-color: var(--line); }
  .text-block.is-dst.is-overflow { border-color: color-mix(in srgb, var(--danger) 55%, var(--line)); }
  .block-meta { display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .block-label { font-size: var(--fs-xs); font-weight: 650; color: var(--fg-muted); }
  .row-key { font-size: var(--fs-xs); color: var(--fg-subtle); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .block-text { margin: 0; font-size: var(--fs-md); line-height: var(--leading-body); color: var(--fg); white-space: pre-wrap; overflow-wrap: anywhere; }
  .block-text.is-src { font-family: var(--font-en); font-size: var(--fs-base); color: var(--fg-2); }
  .focus-area { min-height: 88px; resize: vertical; background: var(--bg-deep); font-size: var(--fs-base); }

  .focus-foot { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 14px 20px; border-top: 1px solid var(--line-soft); background: var(--bg-deep); }
  .focus-foot .end { margin-inline-start: auto; }
  .kbd-on-sage { background: color-mix(in srgb, var(--on-sage) 16%, transparent); border-color: color-mix(in srgb, var(--on-sage) 26%, transparent); color: var(--on-sage); }

  @media (max-width: 780px) {
    .focus-content.has-look { grid-template-columns: minmax(0, 1fr); }
  }
</style>
