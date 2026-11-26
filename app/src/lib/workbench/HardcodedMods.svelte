<script lang="ts">
  import type { Hardcoded } from './ipc';
  import type { WorkbenchState } from './state.svelte';

  // Text players will still see in English: no language file reaches it.
  let { wb, mods }: { wb: WorkbenchState; mods: Hardcoded[] } = $props();
  const strings = $derived(mods.reduce((sum, mod) => sum + mod.count, 0));
</script>

<details class="detail-text">
  <summary class="warning-text">{wb.text.hardcoded.replace('{n}', wb.number(strings)).replace('{m}', wb.number(mods.length))}</summary>
  <ul class="mods">
    {#each mods as mod (mod.jar)}
      <li>
        <p class="mod"><bdi class="mono">{mod.mod_id}</bdi><span class="num">{wb.number(mod.count)}</span></p>
        <ul class="samples">{#each mod.samples as sample, i (i)}<li><bdi>{sample}</bdi></li>{/each}</ul>
      </li>
    {/each}
  </ul>
</details>

<style>
  .mods { display: grid; gap: var(--space-2); margin-top: var(--space-1); }
  .mod { display: flex; gap: var(--space-2); align-items: baseline; color: var(--fg-2); }
  .mod .num { color: var(--fg-muted); }
  .samples { padding-inline-start: var(--space-3); list-style: disc; color: var(--fg-muted); overflow-wrap: anywhere; }
</style>
