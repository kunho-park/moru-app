<script lang="ts">
  import { FileArchive, Folder } from '@lucide/svelte';
  import ExportReceipt from './ExportReceipt.svelte';
  import MapLeftList from './MapLeftList.svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, type Job } from './ipc';
  import { mapCause, mapText } from './mapCopy';
  import { deliveryProblem } from './publication';
  import type { WorkbenchState } from './state.svelte';
  import { withheldCopy, withheldCount } from './withheld';

  let { wb, job, busy = $bindable(false) }: { wb: WorkbenchState; job: Job; busy?: boolean } = $props();
  const text = $derived(mapText(wb.locale));
  const behind = $derived(withheldCopy(wb.locale));
  const saved = $derived(wb.mapCopies.get(job.id));
  // A retry or a review change holds the job: save after it.
  const waiting = $derived(wb.jobBusy(job.id) && !busy);
  let problem = $state<string | null>(null);

  async function save(zip: boolean) {
    if (busy || waiting) return;
    busy = true;
    problem = null;
    try { await wb.saveMap(job.id, zip); }
    catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }
</script>

{#if job.state !== 'completed'}
  <p class="factline">{wb.text.completedOnly}</p>
{:else}
  <p class="factline"><strong title={`${job.source} → ${job.target}`}>{wb.languagePair(job)}</strong>{#if job.instance?.minecraft_version}<span>MC {job.instance.minecraft_version}</span>{/if}</p>
  {#if problem}<Notice text={wb.text} notice={{ title: 'error', cause: deliveryProblem(wb.locale, problem) ?? mapCause(problem, wb.locale) ?? undefined, detail: problem }} />{/if}
  {#if busy}<p class="factline" role="status">{text.saving}</p>{/if}
  <ExportReceipt {wb} {job} />
  {#if saved}
    {#if withheldCount(saved.withheld)}
      <p class="factline"><span class="warning-text">{behind.rows} · {wb.number(withheldCount(saved.withheld))}</span><button type="button" class="control" disabled={busy || waiting} onclick={() => wb.reviewWithheld(job.id, saved.withheld)}>{behind.open}</button></p>
    {/if}
    <MapLeftList {wb} left={saved.left} />
  {/if}
  <div class="actions justify-end">
    <button type="button" class="control" disabled={busy || waiting} onclick={() => save(true)}><FileArchive size={15} strokeWidth={1.5} aria-hidden="true" />{text.saveZip}</button>
    <button type="button" class="control primary" disabled={busy || waiting} onclick={() => save(false)}><Folder size={15} strokeWidth={1.5} aria-hidden="true" />{text.saveFolder}</button>
  </div>
{/if}
