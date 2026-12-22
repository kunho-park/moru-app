<script lang="ts">
  import type { MapInfo } from './ipc';
  import MapLeftList from './MapLeftList.svelte';
  import { mapSources, mapText, unreadableChunks } from './mapCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, map }: { wb: WorkbenchState; map: MapInfo } = $props();
  const text = $derived(mapText(wb.locale));
  const chunks = $derived(unreadableChunks(map));
</script>

<details class="detail-text">
  <summary>{text.sources}</summary>
  <ul class="mt-1 list-disc pl-4">
    {#each mapSources(map, wb.locale) as { label, count } (label)}<li>{label} · {wb.number(count)}</li>{/each}
  </ul>
</details>
<MapLeftList {wb} title={text.left} left={map.left} />
{#if chunks}<p class="factline warning-text">{text.unreadableChunks} · {wb.number(chunks)}</p>{/if}
{#if map.unreadable.files.length}
  <details class="detail-text">
    <summary class="warning-text">{text.unreadableFiles} · {wb.number(map.unreadable.files.length)}</summary>
    <ul class="mono mt-1 list-disc pl-4">{#each map.unreadable.files as path (path)}<li>{path}</li>{/each}</ul>
  </details>
{/if}
