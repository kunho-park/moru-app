<script lang="ts">
  import { Check, ExternalLink, Send } from '@lucide/svelte';
  import ExportReceipt from './ExportReceipt.svelte';
  import InstanceApply from './InstanceApply.svelte';
  import MapExport from './MapExport.svelte';
  import type { Job } from './ipc';
  import { currentCounts, exclusionNote, modShareNote, publicationCopy, publicationStage, publishRefusal, siteHost, withheldNote } from './publication';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const result = $derived(wb.runs.get(job.id)?.result);
  const exclusions = $derived(exclusionNote(wb.locale, job.publication, result));
  // Fixes made in review count, not the run-end summary.
  const desk = $derived(wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  const withheld = $derived(withheldNote(wb.locale, job.publication, currentCounts(desk?.loaded ? desk.rows : null, result?.stats)));
  const error = $derived(result?.publication_error);
  const cause = $derived(publishRefusal(wb.locale, error));
  const stage = $derived(publicationStage(job, wb.webOrigin, Boolean(error)));
  const readyAction = $derived(wb.webOrigin === 'https://moru.gg' ? text.shareOnMoru : text.prepare);
  let opening = $state(false);

  async function openPage() {
    if (opening) return;
    opening = true;
    try { await wb.openPack(job.id); }
    catch (problem) { wb.notify('error', problem); }
    finally { opening = false; }
  }
</script>

{#key job.id}{#if job.is_map}<MapExport {wb} {job} />{:else}<ExportReceipt {wb} {job} /><InstanceApply {wb} {job} />{/if}{/key}
{#if stage !== 'ineligible'}
  <section class="record-card share-card" aria-label={text.share}>
    {#if stage === 'published'}
      <Check size={18} strokeWidth={1.5} class="ok-text shrink-0" aria-hidden="true" />
    {:else}
      <Send size={18} strokeWidth={1.5} class="text-cream shrink-0" aria-hidden="true" />
    {/if}
    <div class="min-w-0 flex-1">
      <strong>{stage === 'published' || stage === 'changed' ? text.published : text.share}</strong>
      {#if stage === 'failed'}
        <p class="text-xs danger-text">{text.failed}{#if cause}{` ${cause}`}{/if}</p>
      {:else if stage === 'unconfirmed'}
        <p class="text-xs warning-text">{text.unconfirmed}</p>
      {:else if stage === 'unavailable'}
        <p class="factline">{wb.text.webUnavailable}</p>
      {:else if job.publication}
        <button type="button" class="site-link" title={job.publication.url} disabled={opening} onclick={openPage}>
          <bdi>{jobName(job)}</bdi><small>{siteHost(job.publication.url)}</small><ExternalLink size={13} strokeWidth={1.5} aria-hidden="true" />
        </button>
      {:else if wb.webOrigin}
        <p class="factline mono">{wb.webOrigin}</p>
      {/if}
      {#if stage === 'changed'}<p class="text-xs warning-text">{text.changedSince}</p>{/if}
      {#if stage === 'published' || stage === 'changed' || stage === 'ready' || stage === 'failed'}
        {#if exclusions}<p class="factline">{exclusions}</p>{/if}
        {#if withheld}<p class="factline">{withheld}</p>{/if}
        {#if stage !== 'ready'}{@const mods = modShareNote(wb.locale, job.publication)}{#if mods}<p class="factline">{mods}</p>{/if}{/if}
      {/if}
    </div>
    {#if stage !== 'unavailable' && stage !== 'published'}
      <button type="button" class={['control', { primary: stage === 'ready' || stage === 'changed' }]} onclick={() => wb.open('publish', job.id)}>
        {stage === 'changed' ? text.publishChangesNext : stage === 'ready' ? readyAction : text.reviewUpload}
      </button>
    {/if}
  </section>
{/if}

<style>
  .share-card { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .share-card > button { margin-inline-start: auto; }
  .site-link { display: inline-flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; text-align: start; text-decoration: underline; text-underline-offset: 2px; overflow-wrap: anywhere; }
  .site-link small { color: var(--fg-2); font-size: var(--text-xs); }
  .site-link:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
</style>
