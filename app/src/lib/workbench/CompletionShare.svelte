<script lang="ts">
  import { Check, Send } from '@lucide/svelte';
  import ExportReceipt from './ExportReceipt.svelte';
  import type { Job } from './ipc';
  import { exclusionNote, publicationCopy, publicationStage } from './publication';
  import type { WorkbenchState } from './state.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const result = $derived(wb.runs.get(job.id)?.result);
  const exclusions = $derived(exclusionNote(wb.locale, job.publication, result));
  const error = $derived(result?.publication_error);
  const stage = $derived(publicationStage(job, wb.webOrigin, Boolean(error)));
  const readyAction = $derived(wb.webOrigin === 'https://moru.gg' ? text.shareOnMoru : text.prepare);
</script>

{#key job.id}<ExportReceipt {wb} {job} />{/key}
{#if stage !== 'ineligible'}
  <section class="record-card share-card" aria-label={text.share}>
    {#if stage === 'published'}
      <Check size={18} strokeWidth={1.5} class="ok-text shrink-0" aria-hidden="true" />
    {:else}
      <Send size={18} strokeWidth={1.5} class="text-cream shrink-0" aria-hidden="true" />
    {/if}
    <div class="min-w-0 flex-1">
      <strong>{stage === 'published' ? text.published : text.share}</strong>
      {#if stage === 'failed'}
        <p class="text-xs danger-text">{text.failed}</p>
      {:else if stage === 'unconfirmed'}
        <p class="text-xs warning-text">{text.unconfirmed}</p>
      {:else if stage === 'unavailable'}
        <p class="factline">{wb.text.webUnavailable}</p>
      {:else if job.publication}
        <p class="factline mono">{job.publication.url}</p>
      {:else if wb.webOrigin}
        <p class="factline mono">{wb.webOrigin}</p>
      {/if}
      {#if stage === 'ready' || stage === 'failed'}<p class="factline">{text.consent}</p>{/if}
      {#if exclusions && (stage === 'published' || stage === 'ready' || stage === 'failed')}
        <p class="factline">{exclusions}</p>
      {/if}
    </div>
    {#if stage !== 'unavailable'}
      <button type="button" class={['control', { primary: stage === 'ready' || stage === 'published' }]} onclick={() => wb.open('publish', job.id)}>
        {stage === 'published' ? text.viewReceipt : stage === 'ready' ? readyAction : text.reviewUpload}
      </button>
    {/if}
  </section>
{/if}

<style>
  .share-card { display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; }
  .share-card button { margin-inline-start: auto; }
</style>
