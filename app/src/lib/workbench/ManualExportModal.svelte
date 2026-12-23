<script lang="ts">
  import { FolderOpen, X } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import ExportPanel from './ExportPanel.svelte';
  import type { JobCard } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale } from './ipc';
  import MapExport from './MapExport.svelte';
  import { displayBytes, publicationCopy } from './publication';
  import type { WorkbenchState } from './state.svelte';

  let {
    wb,
    locale,
    sampleJob = null,
    onClose,
    onExportSample,
  }: {
    wb: WorkbenchState;
    locale: Locale;
    sampleJob?: JobCard | null;
    onClose: () => void;
    onExportSample?: () => void;
  } = $props();

  let base = $derived(baseCopy(locale));
  let f = $derived(flowCopy(locale));
  let pub = $derived(publicationCopy(locale));
  let busy = $state(false);
  let bilingual = $state(false);
  let perMod = $state(false);
  const headingId = $props.id();

  let liveJob = $derived(wb.job?.state === 'completed' ? wb.job : null);
  let totalBytes = $derived(2_480_000 + (bilingual ? 1_920_000 : 0));
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="modal-scrim" onpointerdown={(event) => { if (event.target === event.currentTarget && !busy) onClose(); }}>
  <div class="modal-card wide" role="dialog" aria-modal="true" aria-labelledby={headingId}>
    <header class="drawer-head">
      <div class="head-text">
        <h2 id={headingId} class="drawer-title">{f.ctaManualExport}</h2>
        {#if sampleJob || liveJob}
          <span class="fact-line name-original truncate">{liveJob ? (liveJob.display_name ?? liveJob.modpack) : sampleJob?.pack.name}</span>
        {/if}
      </div>
      <button type="button" class="icon-control quiet" aria-label={base.close} disabled={busy} onclick={onClose}>
        <X size={18} />
      </button>
    </header>

    {#if liveJob}
      <div class="modal-body">
        {#if liveJob.is_map}
          <MapExport {wb} job={liveJob} bind:busy />
        {:else}
          <ExportPanel {wb} job={liveJob} close={onClose} bind:busy />
        {/if}
      </div>
    {:else}
      <div class="modal-body">
        <div class="plate-list">
          <label class="opt-row">
            <input type="checkbox" checked disabled />
            <span class="opt-info"><strong>{pub.resource}</strong><code class="mono">moru-ko_kr.zip</code></span>
            <span class="fact-line">{displayBytes(1_840_000, locale)}</span>
          </label>
          <label class="opt-row">
            <input type="checkbox" checked disabled />
            <span class="opt-info"><strong>{pub.overrides}</strong><code class="mono">overrides/</code></span>
            <span class="fact-line">{displayBytes(640_000, locale)}</span>
          </label>
          <label class="opt-row">
            <input type="checkbox" bind:checked={bilingual} />
            <span class="opt-info"><strong>{pub.bilingual}</strong><code class="mono">moru-bilingual.zip</code></span>
            <span class="fact-line">{displayBytes(1_920_000, locale)}</span>
          </label>
          <label class="opt-row">
            <input type="checkbox" bind:checked={perMod} />
            <span class="opt-info"><strong>{pub.perMod}</strong></span>
            <span class="fact-line">{pub.plusPerMod}</span>
          </label>
        </div>
      </div>
      <footer class="modal-foot">
        <span class="fact-line start">{base.files} {bilingual ? 4 : 2} · ≈ {displayBytes(totalBytes, locale)}</span>
        <button type="button" class="btn btn-ghost" onclick={onClose}>{base.cancel}</button>
        <button type="button" class="btn btn-primary" onclick={() => { onExportSample?.(); onClose(); }}>
          <FolderOpen size={16} aria-hidden="true" />{base.exportChoose}
        </button>
      </footer>
    {/if}
  </div>
</div>

<style>
  .modal-card.wide { width: min(100%, 38rem); }
  .head-text { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .opt-row { display: grid; grid-template-columns: 20px minmax(0, 1fr) auto; align-items: start; gap: 12px; padding: 12px 16px; min-height: 52px; cursor: pointer; }
  .opt-row:has(input:disabled) { cursor: default; }
  .opt-row input { width: 17px; height: 17px; margin-top: 2px; }
  .opt-info { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .opt-info strong { font-size: var(--fs-sm); color: var(--fg); }
  .opt-info code { font-size: var(--fs-xs); color: var(--fg-muted); }
  .modal-foot .start { margin-inline-end: auto; }
</style>
