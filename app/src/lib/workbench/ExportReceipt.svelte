<script lang="ts">
  import { Check, FolderOpen, X } from '@lucide/svelte';
  import { errorDetail, type Job } from './ipc';
  import { publicationCopy } from './publication';
  import type { WorkbenchState } from './state.svelte';
  import Notice from './Notice.svelte';
  let {wb,job,dismiss}:{wb:WorkbenchState;job:Job;dismiss?:()=>void} = $props();
  const text = $derived(publicationCopy(wb.locale));
  const receipt = $derived(wb.lastExport(job.id));
  const directory = $derived(receipt?.directory ?? job.export_directory);
  let busy = $state(false);
  let failure = $state<string|null>(null);
  async function open() {
    if (!directory || busy) return;
    busy = true; failure = null;
    try { await wb.openExportFolder(job.id); }
    catch(error) { failure = errorDetail(error); }
    finally { busy = false; }
  }
</script>
{#if directory}
  <section aria-label={text.saved} class="receipt">
    <Check size={16} class="ok-text" aria-hidden="true" />
    <div><strong role="status">{text.saved}</strong>{#if receipt?.files.length}<small> · {wb.text.files} {wb.number(receipt.files.length)}</small>{/if}
      <button data-export-path type="button" class="path mono" title={directory} disabled={busy} onclick={open}>{directory}</button>
    </div>
    <div class="buttons"><button type="button" class="control" disabled={busy} onclick={open}><FolderOpen size={15} aria-hidden="true" />{text.openFolder}</button>
      {#if dismiss}<button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={dismiss}><X size={14} aria-hidden="true"/></button>{/if}
    </div>
  </section>
  {#if failure}<Notice text={wb.text} notice={{title:'error',detail:failure}} />{/if}
{/if}
<style>
  .receipt {display:grid;grid-template-columns:16px minmax(0,1fr) auto;gap:8px;align-items:center;padding:9px 12px;border:1px solid var(--line);border-radius:var(--radius-card);}
  .path {display:block;color:var(--fg-2);text-decoration:underline;text-underline-offset:2px;text-align:start;overflow-wrap:anywhere;font-size:var(--text-xs);}
  .path:focus-visible {outline:2px solid var(--cream);outline-offset:2px;}
  .buttons {display:flex;gap:4px;align-items:center;}
  small {font-size:var(--text-xs);color:var(--fg-2);}
</style>