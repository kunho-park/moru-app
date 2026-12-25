<script lang="ts">
  import { FileArchive, Folder, Map as MapIcon, Package } from '@lucide/svelte';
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
  const savedPack = $derived(wb.mapPacks.get(job.id));
  const pictures = $derived(saved?.pictures ?? job.after?.pictures ?? 0);
  const jobWay = $derived(job.after?.copy?.way ?? (job.scope?.way === 'pack' ? 'pack' : 'copy'));
  const packCoverage = $derived(wb.mapPackCoverage(job));
  const activeWithheld = $derived(savedPack?.withheld ?? saved?.withheld ?? null);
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
          const drawn = await wb.serial(id, () => wb.client.call('picture', { id, picture: picId })).catch(() => null);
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

  async function savePack() {
    if (busy || waiting) return;
    busy = true;
    problem = null;
    try { await wb.saveMapPack(job.id); }
    catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }
</script>

{#if job.state !== 'completed'}
  <p class="factline">{wb.text.completedOnly}</p>
{:else}
  <p class="factline">
    <strong title={`${job.source} → ${job.target}`}>{wb.languagePair(job)}</strong>
    <span class={['pill', jobWay === 'pack' ? 'pill-sage' : '']}>
      {#if jobWay === 'pack'}<Package size={12} aria-hidden="true" />{text.packOnlyTitle}
      {:else}<MapIcon size={12} aria-hidden="true" />{text.wayCopyTitle}{/if}
    </span>
    {#if job.instance?.minecraft_version}<span>MC {job.instance.minecraft_version}</span>{/if}
    {#if saved}<span>{text.translatedLines} {wb.number(saved.translated)}</span>{/if}
    {#if pictures > 0}
      <span class="pill pill-sage">{text.translatedPictures} · {fmt(text.pictureCount, { n: wb.number(pictures) })}</span>
    {/if}
  </p>
  {#if problem}<Notice text={wb.text} notice={{ title: 'error', cause: deliveryProblem(wb.locale, problem) ?? mapCause(problem, wb.locale) ?? undefined, detail: problem }} />{/if}
  {#if busy}<p class="factline" role="status">{text.saving}</p>{/if}
  <ExportReceipt {wb} {job} />

  {#if packCoverage?.full && jobWay !== 'pack'}
    {@render packOnlyCard(packCoverage)}
  {/if}

  {#if preview}
    <div class="map-export-picture">
      <PictureLook
        picture={preview}
        locale={wb.locale}
        label={text.translatedPictures}
        maxHeight={packCoverage ? 136 : 190}
        compact
        showLeftSummary={false}
      />
    </div>
  {/if}
  {#if activeWithheld && withheldCount(activeWithheld)}
    <p class="factline">
      <span class="warning-text">{behind.rows} · {wb.number(withheldCount(activeWithheld))}</span>
      <button type="button" class="control" disabled={busy || waiting} onclick={() => wb.reviewWithheld(job.id, activeWithheld)}>{behind.open}</button>
    </p>
  {/if}
  {#if saved}
    <MapLeftList {wb} left={saved.left} />
  {/if}

  {#if packCoverage && !packCoverage.full && jobWay !== 'pack'}
    {@render packOnlyCard(packCoverage)}
  {/if}

  <div class="actions justify-end">
    {#if jobWay === 'pack'}
      <button type="button" class="control primary" disabled={busy || waiting} onclick={savePack}>
        <Package size={15} strokeWidth={1.5} aria-hidden="true" />{text.savePack}
      </button>
    {:else}
      <button type="button" class="control" disabled={busy || waiting} onclick={() => save(true)}>
        <FileArchive size={15} strokeWidth={1.5} aria-hidden="true" />{text.saveZip}
      </button>
      <button type="button" class={['control', { primary: !packCoverage?.full }]} disabled={busy || waiting} onclick={() => save(false)}>
        <Folder size={15} strokeWidth={1.5} aria-hidden="true" />{text.saveFolder}
      </button>
    {/if}
  </div>
{/if}

{#snippet packOnlyCard(cov: { covered: number; total: number; full: boolean })}
  <div class={['pack-only-row', { 'is-recommended': cov.full }]}>
    <div class="pack-only-info">
      <div class="pack-only-head">
        <strong>{text.packOnlyTitle}</strong>
        {#if cov.full}
          <span class="pill pill-sage pack-rec-pill">{text.recommended}</span>
        {/if}
        <span class="pill pack-cov-pill">
          {fmt(text.packOnlyCoverage, { covered: wb.number(cov.covered), total: wb.number(cov.total) })}
        </span>
      </div>
      <span class="pack-only-meta">{text.packOnlyLabel}</span>
    </div>
    <button
      type="button"
      class={['control', { primary: cov.full }]}
      disabled={busy || waiting}
      onclick={savePack}
    >
      <Package size={15} strokeWidth={1.5} aria-hidden="true" />{text.savePack}
    </button>
  </div>
{/snippet}

<style>
  .map-export-picture { margin-top: 2px; }
  .pack-only-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px 14px;
    padding: 12px 14px;
    border-radius: var(--radius-card);
    border: 1px solid var(--line);
    background: var(--bg-deep);
  }
  .pack-only-row.is-recommended {
    border-color: color-mix(in srgb, var(--sage) 55%, var(--line));
    background: var(--sage-soft);
  }
  .pack-only-info { display: flex; flex-direction: column; gap: 4px; min-width: 0; flex: 1 1 200px; }
  .pack-only-head { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .pack-only-head strong { font-size: var(--fs-sm); font-weight: 650; color: var(--fg); }
  .pack-rec-pill { border: 1px solid color-mix(in srgb, var(--sage) 50%, transparent); background: var(--surface); }
  .pack-only-row.is-recommended .pack-cov-pill { background: var(--surface); }
  .pack-only-meta { font-size: var(--fs-xs); color: var(--fg-2); }
</style>
