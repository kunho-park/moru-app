<script lang="ts">
  import { FolderDown, LoaderCircle } from '@lucide/svelte';
  import type { Flow } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale } from './ipc';

  let { flow, locale }: { flow: Flow; locale: Locale } = $props();
  let t = $derived(flowCopy(locale));
  let mapOpen = $derived(Boolean(
    (flow.step === 'start' && flow.start?.map)
    || (flow.step === 'check' && flow.check?.pack.map && flow.check.state !== 'checking')
  ));
</script>

{#if flow.dropping}
  <div class="drop-area" role="status">
    <div class={['drop-frame', { 'is-busy': flow.dropping === 'opening' }]}>
      {#if flow.dropping === 'over'}
        <FolderDown size={34} strokeWidth={1.6} aria-hidden="true" />
        <strong>{t.dropHere}</strong>
        <span>{mapOpen ? t.dropKindsMap : t.dropKinds}</span>
      {:else}
        <LoaderCircle size={30} class="spin" aria-hidden="true" />
        <strong>{t.openingPack}</strong>
      {/if}
    </div>
  </div>
{/if}

<style>
  .drop-area {
    position: fixed;
    inset: 0;
    z-index: 60;
    padding: 18px;
    background: color-mix(in srgb, var(--bg-deep) 93%, transparent);
    pointer-events: none;
  }
  .drop-frame {
    height: 100%;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
    border: 2px dashed var(--cream);
    border-radius: var(--radius-stage);
    color: var(--fg-2);
    font-size: var(--fs-sm);
    text-align: center;
  }
  .drop-frame.is-busy { border-color: transparent; }
  .drop-frame strong { font-size: var(--fs-xl); color: var(--fg); }
  .drop-frame :global(svg) { color: var(--cream); }
</style>
