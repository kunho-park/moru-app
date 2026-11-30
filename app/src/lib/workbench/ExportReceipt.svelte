<script lang="ts">
  import { Check, FolderOpen, X } from '@lucide/svelte';
  import { shownPath, type Job } from './ipc';
  import { publicationCopy, receiptTitle } from './publication';
  import type { WorkbenchState } from './state.svelte';
  let {wb,job,dismiss}:{wb:WorkbenchState;job:Job;dismiss?:()=>void} = $props();
  const text = $derived(publicationCopy(wb.locale));
  const receipt = $derived(wb.lastExport(job.id));
  const directory = $derived(receipt?.directory ?? job.export_directory);
  // An export made this session says what it is; otherwise the job does.
  const automatic = $derived(receipt?.automatic ?? job.export_automatic);
  let busy = $state(false);
  // While the folder is being rebuilt, opening it would show the old files.
  const rebuilding = $derived(wb.exporting.has(job.id));
  const title = $derived(receiptTitle(wb.locale, automatic, rebuilding));
  async function open() {
    if (!directory || busy || rebuilding) return;
    busy = true;
    try { await wb.openExportFolder(job.id); }
    finally { busy = false; }
  }
</script>
{#if directory}
  <section aria-label={title} class="receipt">
    <Check size={16} class="ok-text" aria-hidden="true" />
    <div><strong role="status">{title}</strong>{#if receipt?.files.length}<small>{` · ${wb.text.files} ${wb.number(receipt.files.length)}`}</small>{/if}
      <button data-export-path type="button" class="path mono" title={shownPath(directory)} disabled={busy || rebuilding} onclick={open}>{shownPath(directory)}</button>
    </div>
    <div class="buttons"><button type="button" class="control" disabled={busy || rebuilding} onclick={open}><FolderOpen size={15} aria-hidden="true" />{text.openFolder}</button>
      {#if dismiss}<button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={dismiss}><X size={14} aria-hidden="true"/></button>{/if}
    </div>
  </section>
  {#if receipt?.open_error != null}
    <div class="open-warning" role="alert">
      {text.folderNotOpened}
      {#if receipt.open_error}
        <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{receipt.open_error}</pre></details>
      {/if}
    </div>
  {/if}
{/if}
<style>
  .receipt {display:grid;grid-template-columns:16px minmax(0,1fr) auto;gap:8px;align-items:center;padding:9px 12px;border:1px solid var(--line);border-radius:var(--radius-card);}
  .path {display:block;color:var(--fg-2);text-decoration:underline;text-underline-offset:2px;text-align:start;overflow-wrap:anywhere;font-size:var(--text-xs);}
  .path:focus-visible {outline:2px solid var(--cream);outline-offset:2px;}
  .buttons {display:flex;gap:4px;align-items:center;}
  small {font-size:var(--text-xs);color:var(--fg-2);}
  .open-warning {font-size:var(--text-sm);color:var(--fg-2);}
</style>