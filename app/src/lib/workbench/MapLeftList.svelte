<script lang="ts">
  import type { MapLeft } from './ipc';
  import { mapReason, mapText } from './mapCopy';
  import ReviewIssues from './ReviewIssues.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, title, left }: { wb: WorkbenchState; title: string; left: MapLeft[] } = $props();
  const text = $derived(mapText(wb.locale));
  // A big map can keep thousands; the rest are in review.
  const limit = 200;
</script>

{#if left.length}
  <details class="detail-text">
    <summary>{title} · {wb.number(left.length)}</summary>
    <ul class="mt-1 list-disc pl-4">
      {#each left.slice(0, limit) as item, i (`${i}:${item.place}`)}
        <li title={item.place}>
          <bdi>{item.text}</bdi> · {mapReason(item.reason, wb.locale)}{#if item.count > 1} · {text.places.replace('{n}', wb.number(item.count))}{/if}
          {#if item.detail}<ReviewIssues {wb} messages={item.detail.split('\n')} source={item.text} tone="bad" fallback={wb.text.failed} />{/if}
        </li>
      {/each}
    </ul>
    {#if left.length > limit}<p>+ {wb.number(left.length - limit)}</p>{/if}
  </details>
{/if}
