<script lang="ts">
  import { FileArchive, Folder } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import ExportReceipt from './ExportReceipt.svelte';
  import { fmt } from './flowCopy';
  import MapLeftList from './MapLeftList.svelte';
  import Notice from './Notice.svelte';
  import PictureLook from './PictureLook.svelte';
  import { errorDetail, type Job, type MapPicture } from './ipc';
  import { mapCause, mapText } from './mapCopy';
  import { translatedPictureIds } from './mapPictures';
  import { deliveryProblem } from './publication';
  import type { WorkbenchState } from './state.svelte';
  import { withheldCopy, withheldCount } from './withheld';

  let { wb, job, busy = $bindable(false) }: { wb: WorkbenchState; job: Job; busy?: boolean } = $props();
  const text = $derived(mapText(wb.locale));
  const behind = $derived(withheldCopy(wb.locale));
  const saved = $derived(wb.mapCopies.get(job.id));
  const pictures = $derived(saved?.pictures ?? job.after?.copy?.pictures ?? 0);
  // A retry or a review change holds the job: save after it.
  const waiting = $derived(wb.jobBusy(job.id) && !busy);
  let problem = $state<string | null>(null);
  let preview = $state.raw<MapPicture | null>(null);
  let loadedFor = '';

  $effect(() => {
    const id = job.id;
    const count = pictures;
    if (job.state !== 'completed' || count <= 0) {
      preview = null;
      loadedFor = '';
      return;
    }
    const key = `${id}:${count}`;
    if (loadedFor === key) return;
    loadedFor = key;
    let active = true;
    untrack(() => {
      // Reuse a translated picture already fetched by the review desk if available.
      if (wb.reviewDesk?.id === id) {
        for (const entry of wb.reviewDesk.pictures.entries.values()) {
          if (entry.data?.after) { preview = entry.data; return; }
        }
      }
      void (async () => {
        const rows = await wb.serial(id, () => wb.client.call('review_rows', { id, filter: 'all' })).catch(() => []);
        if (!active) return;
        for (const picId of translatedPictureIds(rows).slice(0, 3)) {
          const drawn = await wb.serial(id, () => wb.client.call('map_picture', { id, picture: picId })).catch(() => null);
          if (!active) return;
          if (drawn?.after) { preview = drawn; return; }
        }
      })();
    });
    return () => { active = false; };
  });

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
  <p class="factline">
    <strong title={`${job.source} → ${job.target}`}>{wb.languagePair(job)}</strong>
    {#if job.instance?.minecraft_version}<span>MC {job.instance.minecraft_version}</span>{/if}
    {#if saved}<span>{text.translatedLines} {wb.number(saved.translated)}</span>{/if}
    {#if pictures > 0}
      <span class="pill pill-sage">{text.translatedPictures} · {fmt(text.pictureCount, { n: wb.number(pictures) })}</span>
    {/if}
  </p>
  {#if problem}<Notice text={wb.text} notice={{ title: 'error', cause: deliveryProblem(wb.locale, problem) ?? mapCause(problem, wb.locale) ?? undefined, detail: problem }} />{/if}
  {#if busy}<p class="factline" role="status">{text.saving}</p>{/if}
  <ExportReceipt {wb} {job} />
  {#if preview}
    <div class="map-export-picture">
      <PictureLook picture={preview} locale={wb.locale} label={text.translatedPictures} maxHeight={190} compact showLeftSummary={false} />
    </div>
  {/if}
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

<style>
  .map-export-picture { margin-top: 2px; }
</style>
