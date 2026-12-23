<script lang="ts">
  import { ChevronDown, ChevronRight, Pencil } from '@lucide/svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { rowKey, type ReviewRow } from './ipc';
  import type { Category, ReviewDesk } from './ReviewDesk.svelte';
  import ReviewDiff from './ReviewDiff.svelte';
  import { reviewCopy } from './reviewCopy';
  import { fixReason, shownText } from './reviewText';
  import type { WorkbenchState } from './state.svelte';

  let { wb, desk, open }: { wb: WorkbenchState; desk: ReviewDesk; open: (row: ReviewRow) => void } = $props();
  let t = $derived(reviewCopy(wb.locale));
  const closed = new SvelteSet<Category>();
  /** Groups shown to their last line; the others show their first few. */
  const whole = new SvelteSet<Category>();
  const first = 20;
</script>

{#if !desk.loaded}
  <p class="fact-line" role="status">{wb.text.reviewBusy}</p>
{:else if !desk.corrected.size}
  <p class="fact-line">{t.noIssues}</p>
{:else}
  <div class="groups">
    {#each desk.corrected as [category, rows] (category)}
      <button type="button" class="group-btn" aria-expanded={!closed.has(category)}
        onclick={() => { if (!closed.delete(category)) closed.add(category); }}>
        {#if closed.has(category)}<ChevronRight size={14} aria-hidden="true" />{:else}<ChevronDown size={14} aria-hidden="true" />{/if}
        <span>{t[category]}</span>
        <span class="group-num">{wb.number(rows.length)}</span>
      </button>
      {#if !closed.has(category)}
        <ul class="diffs">
          {#each whole.has(category) ? rows : rows.slice(0, first) as row (rowKey(row.id))}
            {@const reason = row.corrected && fixReason(row.corrected, t[category])}
            <li>
              <button type="button" class="open-row" title={row.id.file} aria-label={`${wb.text.edit} · ${row.id.key}`} onclick={() => open(row)}>
                <code>{row.id.key}</code><Pencil size={13} aria-hidden="true" />
              </button>
              <ReviewDiff before={row.corrected?.before ?? null} after={shownText(row) ?? ''} beforeLabel={wb.text.before} afterLabel={wb.text.after} stacked />
              {#if reason}<p class="reason">{reason}</p>{/if}
            </li>
          {/each}
          {#if !whole.has(category) && rows.length > first}
            <li>
              <button type="button" class="btn btn-sm btn-ghost" onclick={() => whole.add(category)}>{t.more} · {wb.number(rows.length - first)}</button>
            </li>
          {/if}
        </ul>
      {/if}
    {/each}
  </div>
{/if}

<style>
  .groups { border: 1px solid var(--line-soft); border-radius: var(--radius-control); background: var(--surface); overflow: hidden; }
  .group-btn { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 40px; padding: 6px 12px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg); border-top: 1px solid var(--line-soft); }
  .group-btn:first-child { border-top: none; }
  .group-num { margin-inline-start: auto; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .diffs { list-style: none; margin: 0; padding: 8px 12px; display: flex; flex-direction: column; gap: 10px; border-top: 1px solid var(--line-soft); }
  .open-row { display: flex; align-items: center; gap: 6px; max-width: 100%; color: var(--fg-muted); }
  .open-row:hover { color: var(--fg); }
  code { font-family: var(--font-mono); font-size: var(--fs-xs); overflow-wrap: anywhere; text-align: start; }
  .reason { margin-block-start: 4px; font-size: var(--fs-xs); color: var(--fg-2); }
</style>
