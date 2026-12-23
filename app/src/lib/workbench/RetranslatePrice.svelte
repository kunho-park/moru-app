<script lang="ts">
  import { untrack } from 'svelte';
  import { flowCopy } from './flowCopy';
  import type { ReviewRow } from './ipc';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import type { WorkbenchState } from './state.svelte';

  // What translating `rows` again comes to, beside the button that does it.
  let { wb, d, rows }: { wb: WorkbenchState; d: ReviewDesk; rows: ReviewRow[] } = $props();

  let f = $derived(flowCopy(wb.locale));
  let known = $derived(d.priceOf(rows));

  $effect(() => {
    const asked = rows;
    if (known || !asked.length || d.busy) return;
    // Whoever only passes by asks for nothing.
    const timer = setTimeout(() => untrack(() => void d.price(asked)), 250);
    return () => clearTimeout(timer);
  });
</script>

{#if known?.quote}
  <span class="price">{wb.quoteText(known.quote)}</span>
{:else if known?.problem}
  <span class="warning-text price" role="alert" title={known.problem}>{f.priceFailedTitle}</span>
{/if}

<style>
  .price { font-size: var(--fs-xs); font-variant-numeric: tabular-nums; }
  .price:not(.warning-text) { color: var(--fg-muted); }
</style>
