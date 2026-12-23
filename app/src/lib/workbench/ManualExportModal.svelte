<script lang="ts">
  import { X } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import ExportPanel from './ExportPanel.svelte';
  import { flowCopy } from './flowCopy';
  import type { Job, Locale } from './ipc';
  import MapExport from './MapExport.svelte';
  import { modal } from './modal';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb, job, locale, onClose }: { wb: WorkbenchState; job: Job; locale: Locale; onClose: () => void } = $props();

  let base = $derived(baseCopy(locale));
  let f = $derived(flowCopy(locale));
  let busy = $state(false);
  const headingId = $props.id();
  const leave = () => { if (!busy) onClose(); };
  const show = modal(leave);
</script>

<dialog class="modal-scrim" aria-labelledby={headingId} {@attach show}
  onpointerdown={(event) => { if (event.target === event.currentTarget) leave(); }}>
  <div class="modal-card wide">
    <header class="drawer-head">
      <div class="head-text">
        <h2 id={headingId} class="drawer-title">{f.ctaManualExport}</h2>
        <span class="fact-line name-original truncate">{jobName(job)}</span>
      </div>
      <button type="button" class="icon-control quiet" aria-label={base.close} disabled={busy} onclick={onClose}>
        <X size={18} />
      </button>
    </header>
    <div class="modal-body">
      {#if job.is_map}
        <MapExport {wb} {job} bind:busy />
      {:else}
        <ExportPanel {wb} {job} close={onClose} bind:busy />
      {/if}
    </div>
  </div>
</dialog>

<style>
  .modal-card.wide { width: min(100%, 38rem); }
  .head-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
</style>
