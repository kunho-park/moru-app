<script lang="ts">
  import { RefreshCw } from '@lucide/svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import Notice from './Notice.svelte';
  import type { Job, Stats } from './ipc';
  import { modelName } from './providers';
  import { publicationCopy } from './publication';
  import type { WorkbenchState } from './state.svelte';

  let { wb, job, stats }: { wb: WorkbenchState; job: Job; stats: Stats } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const desk = $derived(wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  // A loaded review desk also counts the rows fixed there after the run.
  const failed = $derived(desk?.loaded ? desk.counts.failed : stats.failed_entries);
  const retry = $derived(wb.retries.get(job.id));
  const clock = createSubscriber(update => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });
  const elapsed = $derived.by(() => {
    if (!retry?.busy) return null;
    clock();
    return wb.elapsed(Math.floor((Date.now() - retry.started) / 1000));
  });
</script>

{#if job.state === 'completed' && !job.is_mock && (failed > 0 || retry)}
  <div class="actions">
    {#if retry?.busy}
      <p class="factline" role="status">
        <strong>{retry.cancelled ? text.stopping : text.retrying}</strong>
        {#if retry.total != null}<span>{wb.number(retry.done)} / {wb.number(retry.total)}</span>{/if}
        {#if elapsed}<span>{wb.text.elapsed} {elapsed}</span>{/if}
      </p>
      {#if retry.controlId}
        <button type="button" class="control quiet" disabled={retry.cancelled} onclick={() => wb.cancelRetry(job.id)}>{wb.text.cancel}</button>
      {/if}
      {#if retry.total}<progress class="run-meter" max={retry.total} value={retry.done}></progress>{/if}
    {:else if failed > 0}
      <button type="button" class="control" disabled={wb.jobBusy(job.id)} onclick={() => wb.retryFailed(job)}>
        <RefreshCw size={13} strokeWidth={1.5} aria-hidden="true" />
        {text.retryFailed.replace('{count}', wb.number(failed))}
      </button>
    {/if}
    {#if retry?.outcome}
      <p class="factline" role="status">
        <span>{text.fixedRows} <strong>{wb.number(retry.outcome.fixed)}</strong></span>
        <span>{text.stillFailed} <strong>{wb.number(retry.outcome.failed)}</strong></span>
      </p>
    {/if}
    {#if retry?.switched}
      <p class="factline switched" title={retry.switched}><span>{wb.text.model_switched} · <strong>{modelName(retry.switched)}</strong></span></p>
    {/if}
  </div>
  {#if retry?.error}<Notice text={wb.text} notice={{ title: 'error', detail: retry.error }} dismiss={() => wb.retries.delete(job.id)} />{/if}
{/if}

<style>
  .switched { padding-inline-start: 6px; border-inline-start: 2px solid var(--info); color: var(--fg-2); overflow-wrap: anywhere; }
</style>
