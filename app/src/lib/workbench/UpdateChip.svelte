<script lang="ts">
  import { RefreshCw } from '@lucide/svelte';
  import { onMount } from 'svelte';
  import { updateChip, updateCopy } from './appUpdate';
  import { errorDetail, type UpdateView } from './ipc';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let view = $state<UpdateView | null>(null);
  let installing = $state(false);
  let text = $derived(updateCopy(wb.locale));
  let chip = $derived(updateChip(view, installing, text));

  onMount(() => {
    // Only the installed app updates itself; the QA bridge has no updater.
    if (wb.client.kind !== 'native') return;
    wb.client.call('update_watch', {}, next => { view = next; })
      .then(current => { view = current; })
      .catch(() => { view = null; });
  });

  async function install() {
    if (chip?.waiting) return;
    installing = true;
    try { view = await wb.client.call('update_install', {}); }
    catch (error) { wb.notice = { title: 'error', cause: text.failed, detail: errorDetail(error) }; }
    finally { installing = false; }
  }
</script>

{#if chip}
  <!-- aria-disabled keeps the waiting chip focusable, so its reason can be read. -->
  <button type="button" class="update-chip" aria-disabled={chip.waiting} title={view?.version ? `moru ${view.version}` : undefined} onclick={install}>
    <RefreshCw size={12} strokeWidth={1.5} aria-hidden="true" />
    <span class="truncate">{chip.label}</span>
  </button>
{/if}

<style>
  .update-chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-width: 0;
    min-height: 40px;
    padding: 0 12px;
    border: 1px solid color-mix(in srgb, var(--sage) 45%, var(--line));
    border-radius: var(--radius-full);
    background: var(--sage-soft);
    color: var(--ok);
    font-size: var(--fs-xs);
    font-weight: 650;
    white-space: nowrap;
    transition: background-color var(--dur-fast) ease, color var(--dur-fast) ease;
  }
  .update-chip:hover:not([aria-disabled='true']) { background: var(--sage); color: var(--on-sage); }
  .update-chip[aria-disabled='true'] { border-color: var(--line); background: var(--surface-2); color: var(--fg-muted); cursor: default; }
  .update-chip:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
</style>
