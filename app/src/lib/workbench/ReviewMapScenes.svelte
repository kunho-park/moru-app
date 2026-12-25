<script lang="ts">
  import { Check, CircleAlert, MapPin, RefreshCw, Search, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import { copy as baseCopy } from './copy';
  import { fmt } from './flowCopy';
  import { rowKey, type Job, type LookDraft, type ReviewRow } from './ipc';
  import { laneName } from './laneFiles.svelte';
  import { mapList, sceneName } from './mapCopy';
  import { groupSceneRowsByLook, inspectLookOverflow, lookRowKey, overflowSummaryFor, type SceneLookGroup } from './mapLooks';
  import { isPictureRow } from './mapPictures';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import { reviewCopy } from './reviewCopy';
  import ReviewIssues from './ReviewIssues.svelte';
  import ReviewLook from './ReviewLook.svelte';
  import { placeRowIndex, rowLook, rowLookRevision } from './reviewLook';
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
  let savingGroup = $state<string | null>(null);
  let visibleGroups = new SvelteMap<string, boolean>();
  let focusedField = $state<string | null>(null);

  type SceneSection = {
    id: string;
    title: string;
    groups: SceneLookGroup[];
  };

  let worldRows = $derived.by(() => {
    const list = d.rows.filter(r => !isPictureRow(r) && (Boolean(job.is_map) || r.id.file.startsWith('level.dat!/') || d.places.get(r.id.file)?.kind === 'world'));
    const at = (r: ReviewRow) => d.sceneAt(r) ?? Infinity;
    return list.toSorted((a, b) => (at(a) < at(b) ? -1 : at(a) > at(b) ? 1 : 0));
  });

  let sections = $derived.by<SceneSection[]>(() => {
    const byBucket = new Map<string, { title: string; rows: ReviewRow[] }>();
    for (const row of worldRows) {
      const sceneIdx = d.sceneAt(row);
      const scene = sceneIdx !== undefined ? d.scenes[sceneIdx] : undefined;
      const bucketId = scene ? `scene:${sceneIdx}` : `file:${row.id.file}`;
      const existing = byBucket.get(bucketId);
      if (existing) {
        existing.rows.push(row);
      } else {
        const title = (scene && sceneName(scene, wb.locale))
          ?? mapList(row.id.file, wb.locale)
          ?? d.places.get(row.id.file)?.name
          ?? laneName(row.id.file, wb.locale);
        byBucket.set(bucketId, { title, rows: [row] });
      }
    }
    const out: SceneSection[] = [];
    for (const [id, { title, rows }] of byBucket) {
      const groups = groupSceneRowsByLook(rows, r => d.looks.get(r.id.file, r.id.key)?.data);
      out.push({ id, title, groups });
    }
    return out;
  });

  function groupHasIssue(group: SceneLookGroup): boolean {
    if (group.rows.some(r => r.status === 'failed' || r.status === 'warning' || d.withheld.has(rowKey(r.id)))) {
      return true;
    }
    const place = d.looks.get(group.anchor.id.file, group.anchor.id.key)?.data?.places[0];
    if (!place) return false;
    const ov = inspectLookOverflow(place, false);
    return ov.cutChars > 0 || ov.overLines > 0 || ov.refused.length > 0;
  }

  let allGroups = $derived(sections.flatMap(sec => sec.groups));
  let issueGroupCount = $derived(allGroups.filter(groupHasIssue).length);

  let shownSections = $derived.by(() => {
    const q = query.trim().toLocaleLowerCase();
    return sections
      .map(sec => ({
        ...sec,
        groups: sec.groups.filter(group => {
          if (filter === 'issues' && !groupHasIssue(group)) return false;
          if (!q) return true;
          return group.rows.some(r =>
            r.source_text.toLocaleLowerCase().includes(q)
            || (r.translated_text ?? '').toLocaleLowerCase().includes(q)
            || r.id.key.toLocaleLowerCase().includes(q)
            || sec.title.toLocaleLowerCase().includes(q),
          );
        }),
      }))
      .filter(sec => sec.groups.length > 0);
  });

  function groupDrafts(group: SceneLookGroup): LookDraft[] {
    const out: LookDraft[] = [];
    for (const row of group.rows) {
      const key = rowKey(row.id);
      if (drafts.has(key)) {
        out.push({ file: row.id.file, key: row.id.key, text: drafts.get(key)! });
      }
    }
    return out;
  }

  function groupRevision(group: SceneLookGroup): string {
    return group.rows.map(rowLookRevision).join('\n');
  }

  // Load the first groups right away and keep visible looks live on every keystroke.
  $effect(() => {
    const toAsk: { file: string; key: string; rev: string; texts: LookDraft[] }[] = [];
    let seen = 0;
    for (const sec of shownSections) {
      for (const group of sec.groups) {
        const gKey = lookRowKey(group.anchor.id.file, group.anchor.id.key);
        const shouldLoad = seen < 8 || Boolean(visibleGroups.get(gKey));
        seen++;
        if (shouldLoad) {
          toAsk.push({
            file: group.anchor.id.file,
            key: group.anchor.id.key,
            rev: groupRevision(group),
            texts: groupDrafts(group),
          });
        }
      }
    }
    untrack(() => {
      for (const item of toAsk) {
        void d.looks.ensure(item.file, item.key, item.rev, item.texts);
      }
    });
  });

  function observeGroup(node: HTMLElement, gKey: string) {
    if (typeof IntersectionObserver === 'undefined') {
      visibleGroups.set(gKey, true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some(e => e.isIntersecting)) {
          visibleGroups.set(gKey, true);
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

  function dirtyRows(group: SceneLookGroup): ReviewRow[] {
    return group.rows.filter(isDirty);
  }

  function setDraft(row: ReviewRow, value: string) {
    const key = rowKey(row.id);
    const saved = shownText(row) ?? '';
    if (value === saved) drafts.delete(key);
    else drafts.set(key, value);
    rowErrors.delete(key);
  }

  function resetGroup(group: SceneLookGroup) {
    for (const row of group.rows) {
      const key = rowKey(row.id);
      drafts.delete(key);
      rowErrors.delete(key);
    }
  }

  async function applyRows(group: SceneLookGroup, rows: ReviewRow[]) {
    if (!rows.length || d.busy) return;
    const gKey = lookRowKey(group.anchor.id.file, group.anchor.id.key);
    const edits = rows.map(row => ({ id: row.id, text: currentValue(row) }));
    savingGroup = gKey;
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
      savingGroup = null;
    }
  }

  async function keepSourceRow(group: SceneLookGroup, row: ReviewRow) {
    if (d.busy) return;
    setDraft(row, row.source_text);
    await applyRows(group, [row]);
  }

  function fieldRows(row: ReviewRow): number {
    const text = currentValue(row);
    const lines = Math.max(row.source_text.split('\n').length, text.split('\n').length);
    if (lines > 1) return Math.min(6, lines);
    return text.length > 44 || row.source_text.length > 44 ? 2 : 1;
  }

  function onFieldKeydown(event: KeyboardEvent, group: SceneLookGroup, row: ReviewRow) {
    if (event.isComposing || event.keyCode === 229) return;
    const key = rowKey(row.id);
    if (event.key === 'Escape') {
      event.preventDefault();
      drafts.delete(key);
      rowErrors.delete(key);
      return;
    }
    const multiline = row.source_text.includes('\n') || currentValue(row).includes('\n');
    const submitSingle = !multiline && event.key === 'Enter' && !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
    const submitCtrl = event.key === 'Enter' && (event.ctrlKey || event.metaKey);
    if ((submitSingle || submitCtrl) && isDirty(row)) {
      event.preventDefault();
      void applyRows(group, [row]);
    }
  }
</script>

<div class="scenes-wrap">
  <div class="scenes-toolbar">
    <div class="chip-row" role="group" aria-label={wb.text.review}>
      <button
        type="button"
        class={['chip-btn', { 'is-active': filter === 'all' }]}
        aria-pressed={filter === 'all'}
        onclick={() => (filter = 'all')}
      >
        <span>{t.pictureFilterAll}</span>
        <span class="chip-num">{num.format(allGroups.length)}</span>
      </button>
      {#if issueGroupCount > 0}
        <button
          type="button"
          class={['chip-btn', { 'is-active': filter === 'issues' }]}
          aria-pressed={filter === 'issues'}
          onclick={() => (filter = 'issues')}
        >
          <TriangleAlert size={14} class="warning-text" aria-hidden="true" />
          <span>{t.pictureFilterIssues}</span>
          <span class="chip-num">{num.format(issueGroupCount)}</span>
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

  {#if shownSections.length === 0}
    <div class="plate plate-pad empty-scenes">
      <MapPin size={22} class="subtle" aria-hidden="true" />
      <p class="fact-line">{t.lookSceneEmpty}</p>
    </div>
  {:else}
    <div class="scene-sections">
      {#each shownSections as section (section.id)}
        <section class="scene-section" aria-label={section.title}>
          <header class="scene-head">
            <MapPin size={14} class="cream-ic" aria-hidden="true" />
            <h2 class="scene-title">{section.title}</h2>
            <span class="pill">{fmt(t.rows, { n: num.format(section.groups.reduce((s, g) => s + g.rows.length, 0)) })}</span>
          </header>

          <div class="scene-cards">
            {#each section.groups as group (rowKey(group.anchor.id))}
              {@const gKey = lookRowKey(group.anchor.id.file, group.anchor.id.key)}
              {@const gDrafts = groupDrafts(group)}
              {@const look = rowLook(group.anchor, d, wb.locale, { isMap: true, texts: gDrafts })}
              {@const place = look?.kind === 'game' ? look.entry?.data?.places[0] ?? null : null}
              {@const pending = dirtyRows(group)}
              {@const isSaving = savingGroup === gKey}
              {@const activeFieldRow = group.rows.find(r => rowKey(r.id) === focusedField)}
              {@const activeRowIdx = activeFieldRow ? placeRowIndex(place, activeFieldRow.id.file, activeFieldRow.id.key) : null}

              <article class="plate scene-card" {@attach (node) => observeGroup(node, gKey)}>
                {#if pending.length > 0}
                  <div class="scene-card-bar">
                    <span class="fact-line">{fmt(t.pictureApplyAll, { n: num.format(pending.length) })}</span>
                    <div class="scene-card-actions">
                      <button
                        type="button"
                        class="btn btn-sm btn-primary"
                        disabled={!!d.busy || isSaving}
                        onclick={() => void applyRows(group, pending)}
                      >
                        <Check size={14} aria-hidden="true" />
                        {pending.length === 1 ? t.pictureApply : fmt(t.pictureApplyAll, { n: num.format(pending.length) })}
                      </button>
                      <button
                        type="button"
                        class="btn btn-sm btn-ghost"
                        disabled={!!d.busy || isSaving}
                        onclick={() => resetGroup(group)}
                      >
                        {base.cancel}
                      </button>
                    </div>
                  </div>
                {/if}

                <div class={['scene-card-body', { 'has-look': Boolean(look) }]}>
                  {#if look}
                    <div class="scene-visual">
                      <ReviewLook
                        {look}
                        locale={wb.locale}
                        maxHeight={480}
                        deskBusy={!!d.busy}
                        activeRow={activeRowIdx}
                      />
                    </div>
                  {/if}

                  <div class="scene-fields">
                    {#each group.rows as row, lineIdx (rowKey(row.id))}
                      {@const key = rowKey(row.id)}
                      {@const dirty = isDirty(row)}
                      {@const errors = rowErrors.get(key) ?? []}
                      {@const pRowIdx = placeRowIndex(place, row.id.file, row.id.key)}
                      {@const badge = pRowIdx !== null ? overflowSummaryFor(place, wb.locale, pRowIdx) : null}
                      <div
                        class={[
                          'scene-line',
                          {
                            'is-dirty': dirty,
                            'is-warn': !dirty && (row.status === 'warning' || badge?.tone === 'warn'),
                            'is-bad': !dirty && (row.status === 'failed' || badge?.tone === 'danger'),
                          },
                        ]}
                      >
                        <div class="scene-line-head">
                          <span class="scene-line-num mono">{lineIdx + 1}</span>
                          <span class="scene-line-src" lang={job.source.replaceAll('_', '-')}>
                            {#each placeholderParts(row.source_text) as part, i (i)}
                              {#if i % 2}<span class="tok">{part}</span>{:else}{part}{/if}
                            {/each}
                          </span>
                          {#if badge}
                            <span class={['pill', badge.tone === 'danger' ? 'pill-danger' : 'pill-warn']}>
                              {badge.label}
                            </span>
                          {:else if row.reviewed && !dirty}
                            <Check size={14} class="ok-text scene-line-check" aria-hidden="true" />
                          {/if}
                        </div>

                        <textarea
                          class="text-input scene-line-input"
                          aria-label={`${section.title} · ${row.id.key}`}
                          placeholder={t.picturePlaceholder}
                          rows={fieldRows(row)}
                          value={currentValue(row)}
                          disabled={!!d.busy}
                          lang={job.target.replaceAll('_', '-')}
                          onfocus={() => (focusedField = key)}
                          onblur={() => { if (focusedField === key) focusedField = null; }}
                          oninput={(event) => setDraft(row, event.currentTarget.value)}
                          onkeydown={(event) => onFieldKeydown(event, group, row)}
                        ></textarea>

                        {#if row.errors.length > 0 && !badge}
                          <ReviewIssues
                            {wb}
                            messages={row.errors}
                            source={row.source_text}
                            tone={row.status === 'failed' ? 'bad' : row.status === 'warning' ? 'warn' : null}
                            fallback={wb.text[row.status]}
                          />
                        {/if}

                        {#if errors.length > 0}
                          <div class="scene-line-err" role="alert">
                            <CircleAlert size={13} class="danger-text" aria-hidden="true" />
                            <span>{errors.join(' · ')}</span>
                          </div>
                        {/if}

                        {#if dirty || row.status === 'failed' || row.status === 'warning' || badge}
                          <div class="scene-line-actions">
                            {#if dirty}
                              <button
                                type="button"
                                class="btn btn-sm btn-primary"
                                disabled={!!d.busy || isSaving}
                                onclick={() => void applyRows(group, [row])}
                              >
                                <Check size={13} aria-hidden="true" />{t.pictureApply}
                              </button>
                              <button
                                type="button"
                                class="btn btn-sm btn-ghost"
                                disabled={!!d.busy || isSaving}
                                onclick={() => { drafts.delete(key); rowErrors.delete(key); }}
                              >
                                {base.cancel}
                              </button>
                            {/if}
                            <button
                              type="button"
                              class="btn btn-sm btn-ghost"
                              disabled={!!d.busy || isSaving}
                              onclick={() => void keepSourceRow(group, row)}
                            >
                              {t.keepSource}
                            </button>
                            {#if !job.is_mock && (row.status === 'failed' || row.status === 'warning')}
                              <button
                                type="button"
                                class="btn btn-sm btn-ghost"
                                disabled={!!d.busy || isSaving}
                                onclick={() => void d.retranslate([row])}
                              >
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
        </section>
      {/each}
    </div>
  {/if}
</div>

<style>
  .scenes-wrap { display: flex; flex-direction: column; gap: 14px; min-width: 0; }
  .scenes-toolbar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .chip-num { font-size: var(--fs-xs); color: var(--fg-muted); font-variant-numeric: tabular-nums; }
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

  .empty-scenes { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 8px; padding: 48px 20px; text-align: center; }

  .scene-sections { display: flex; flex-direction: column; gap: 20px; }
  .scene-section { display: flex; flex-direction: column; gap: 10px; }
  .scene-head { display: flex; align-items: center; gap: 8px; padding-inline: 2px; }
  .scene-head :global(.cream-ic) { color: var(--cream); flex: none; }
  .scene-title { margin: 0; font-size: var(--fs-sm); font-weight: 650; color: var(--fg); }

  .scene-cards { display: flex; flex-direction: column; gap: 12px; }
  .scene-card { overflow: hidden; display: flex; flex-direction: column; }
  .scene-card-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 14px;
    background: var(--cream-soft);
    border-bottom: 1px solid var(--line-soft);
  }
  .scene-card-actions { display: inline-flex; align-items: center; gap: 6px; }

  .scene-card-body { padding: 14px 16px; display: flex; flex-direction: column; gap: 12px; }
  .scene-card-body.has-look {
    display: grid;
    grid-template-columns: minmax(0, 1.25fr) minmax(260px, 1fr);
    gap: 14px;
    align-items: start;
  }
  .scene-visual { min-width: 0; }
  @media (min-width: 861px) {
    .scene-visual { position: sticky; top: calc(var(--chrome-h) + 12px); }
  }

  .scene-fields { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .scene-line {
    display: flex;
    flex-direction: column;
    gap: 7px;
    padding: 10px 12px;
    border-radius: var(--radius-card);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
  }
  .scene-line.is-dirty { border-color: var(--cream); background: var(--cream-soft); }
  .scene-line.is-warn { border-color: color-mix(in srgb, var(--warn) 45%, var(--line)); background: var(--warn-soft); }
  .scene-line.is-bad { border-color: color-mix(in srgb, var(--danger) 45%, var(--line)); background: var(--danger-soft); }

  .scene-line-head { display: flex; align-items: baseline; gap: 8px; min-width: 0; }
  .scene-line-num { font-size: var(--fs-xs); color: var(--fg-subtle); flex: none; }
  .scene-line-src {
    font-family: var(--font-en);
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
    flex: 1;
    min-width: 0;
  }
  .scene-line-head :global(.scene-line-check) { flex: none; align-self: center; }

  .scene-line-input { min-height: 38px; padding: 8px 10px; font-size: var(--fs-sm); line-height: var(--leading-ui); resize: vertical; background: var(--bg); }
  .scene-line-err { display: flex; align-items: flex-start; gap: 6px; font-size: var(--fs-xs); color: var(--danger); }
  .scene-line-err :global(svg) { flex: none; margin-top: 2px; }
  .scene-line-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }

  @media (max-width: 860px) {
    .scene-card-body.has-look { grid-template-columns: minmax(0, 1fr); }
  }
</style>
