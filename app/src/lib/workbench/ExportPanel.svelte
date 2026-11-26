<script lang="ts">
  import { FolderOpen } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import InstanceApply from './InstanceApply.svelte';
  import Notice from './Notice.svelte';
  import { errorDetail, type ExportResult, type Job } from './ipc';
  import { artifactAmount, artifactFacts, currentCounts, displayBytes, publicationCopy, type ArtifactFact } from './publication';
  import type { WorkbenchState } from './state.svelte';
  let { wb, job, close, busy = $bindable(false) }: {wb: WorkbenchState; job: Job|null; close:()=>void; busy?:boolean} = $props();
  const text = $derived(publicationCopy(wb.locale));
  const result = $derived(job && wb.runs.get(job.id)?.result);
  // Fixes made in review count, not the run-end summary.
  const desk = $derived(job && wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  const counts = $derived(currentCounts(desk?.loaded ? desk.rows : null, result?.stats));
  const offer = $derived(job?.state === 'completed' ? wb.exportManifest(job.id) : null);
  // A window the chat opened starts with the variants it filled in.
  let bilingual = $state(untrack(() => wb.dialog?.export?.bilingual) ?? false);
  let perMod = $state(untrack(() => wb.dialog?.export?.per_mod) ?? false);
  let problem = $state<string|null>(null);
  // A retry, review change or export rebuild holds the job: export after it.
  const waiting = $derived(Boolean(job && wb.jobBusy(job.id)) && !busy);
  function byteTotal(files: readonly ArtifactFact[]): number | undefined {
    let total = 0;
    for (const file of files) {
      if (file.size == null) return undefined;
      total += file.size;
    }
    return total;
  }

  async function submit(hasBilingual: boolean, hasResource: boolean) {
    if (!job || busy || waiting) return;
    busy = true;
    problem = null;
    try { await wb.exportFiles(job.id, { bilingual: hasBilingual && bilingual, per_mod: hasResource && perMod }); }
    catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }
</script>
{#if !job}<p class="factline">{wb.text.noJob}</p>
{:else if job.state !== 'completed'}<p class="factline">{wb.text.completedOnly}</p>
{:else}
  <div class="summary">
    <strong title={`${job.source} → ${job.target}`}>{wb.languagePair(job)}</strong>
    {#if job.instance?.version}<span>{job.instance.version}</span>{/if}
    {#if job.instance?.minecraft_version}<span>MC {job.instance.minecraft_version}</span>{/if}
    {#if job.is_example}<span class="badge">{wb.text.example}</span>{/if}
  </div>
  {#if counts}<p class="factline">{wb.text.passed} {wb.number(counts.translated_entries)} · {wb.text.failed} {wb.number(counts.failed_entries)}</p>{/if}
  {#await offer}
    <p class="factline" role="status">{text.readingFiles}</p>
  {:then manifest}
    {@render options(manifest)}
  {:catch error}
    {@render options(null, errorDetail(error))}
  {/await}
{/if}

{#snippet options(manifest: ExportResult | null, readError?: string)}
  {@const files = artifactFacts(manifest)}
  {@const primary = files.filter(file => !file.bilingual)}
  {@const variants = files.filter(file => file.bilingual)}
  {@const hasResource = primary.some(file => file.kind === 'resource')}
  {@const selection = bilingual && variants.length ? files : primary}
  {@const total = byteTotal(selection)}
  <form onsubmit={event => { event.preventDefault(); void submit(Boolean(variants.length), hasResource); }}>
    <fieldset disabled={busy}>
      <legend>{text.outputs}</legend>
      {#each primary as file (file.path)}
        <label class="option">
          <input type="checkbox" checked disabled aria-label={file.kind ? text[file.kind] : file.name} />
          <span class="description">
            <strong>{file.kind ? text[file.kind] : file.name}</strong>
            <code>{file.name}</code>
          </span>
          <span class="amount">{artifactAmount(file, wb.locale)}</span>
        </label>
      {/each}
      {#if variants.length}
        {@const size = byteTotal(variants)}
        <label class="option">
          <input type="checkbox" name="bilingual" bind:checked={bilingual} aria-label={text.bilingual} />
          <span class="description"><strong>{text.bilingual}</strong>
            {#each variants as file (file.path)}<code>{file.name}</code>{/each}
          </span>
          {#if size != null}<span class="amount">{displayBytes(size, wb.locale)}</span>{/if}
        </label>
      {/if}
      {#if hasResource}
        <label class="option">
          <input type="checkbox" name="per_mod" bind:checked={perMod} aria-label={text.perMod} />
          <span class="description"><strong>{text.perMod}</strong></span>
        </label>
      {/if}
      {#if !files.length}<p class="factline">{text.noManifest}</p>{/if}
    </fieldset>
    {#if job}<div class="apply-slot"><InstanceApply {wb} {job} /></div>{/if}
    {#if problem || readError || result?.export_error}
      <Notice text={wb.text} notice={{title:'error', detail:problem ?? readError ?? result?.export_error ?? undefined}} />
    {/if}
    <footer>
      <span>{wb.text.files} {files.length ? wb.number(selection.length) : '—'}{#if perMod && hasResource}{` · ${text.plusPerMod}`}{:else if files.length && total != null}{` · ≈ ${displayBytes(total, wb.locale)}`}{/if}</span>
      <button type="button" class="control quiet" disabled={busy} onclick={close}>{wb.text.cancel}</button>
      <button type="submit" class="control primary" disabled={busy || waiting}><FolderOpen size={15} aria-hidden="true" />{busy ? wb.text.exporting : waiting ? wb.text.working : wb.text.exportChoose}</button>
    </footer>
  </form>
{/snippet}
<style>
  .summary, footer {display:flex;align-items:center;gap:10px;}
  .summary { flex-wrap:wrap;color:var(--fg-2);font-size:var(--text-xs); }
  .summary strong { color:var(--fg); }
  fieldset { min-width:0;border-block:1px solid var(--line);padding:0; }
  legend { padding-block:4px;color:var(--fg-2);font-size:var(--text-xs); }
  .option { display:grid;grid-template-columns:18px minmax(0,1fr) auto;align-items:start;gap:10px;padding:9px 0;cursor:pointer; }
  .option:has(input:disabled) { cursor:default; }
  .option + .option { border-top:1px solid var(--line-soft); }
  input { width:16px;height:16px;margin-top:2px;accent-color:var(--cream); }
  .description { display:grid;gap:2px; }
  code, .amount { color:var(--fg-2);font-size:var(--text-xs); }
  code { overflow-wrap:anywhere;font-family:var(--font-mono); }
  .amount { text-align:end;font-variant-numeric:tabular-nums;white-space:nowrap; }
  .apply-slot { margin-top:12px; }
  /* The dialog scrolls; its action row stays in view, also in small windows. */
  footer {position:sticky;bottom:0;z-index:1;flex-wrap:wrap;margin:12px -16px -16px;padding:12px 16px 16px;border-top:1px solid var(--line);background:var(--surface);}
  footer span {margin-inline-end:auto;color:var(--fg-2);font-size:var(--text-xs);}
</style>
