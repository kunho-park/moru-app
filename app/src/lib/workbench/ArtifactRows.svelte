<script lang="ts">
  import { File, FileArchive } from '@lucide/svelte';
  import type { ExportResult } from './ipc';
  import { artifactFacts, displayBytes, publicationCopy } from './publication';
  import type { WorkbenchState } from './state.svelte';
  let { wb, manifest }: { wb: WorkbenchState; manifest: ExportResult | null | undefined } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const files = $derived(artifactFacts(manifest));
</script>
<section aria-label={wb.text.files}>
  <div class="heading"><span>{wb.text.files}</span>{#if manifest}<span>{wb.number(manifest.files.length)}</span>{/if}</div>
  {#if manifest?.files.length}
    <ul>
      {#each files as {path, name, kind, size} (path)}
        <li>
          {#if name.endsWith('.zip')}<FileArchive size={16} aria-hidden="true" />{:else}<File size={16} aria-hidden="true" />{/if}
          <div><strong>{kind ? text[kind] : wb.text.files}</strong><code>{name}</code></div>
          {#if size != null}<small>{displayBytes(size, wb.locale)}</small>{/if}
        </li>
      {/each}
    </ul>
    {#if files.some(f => f.kind === 'resource') && files.some(f => f.kind === 'overrides')}<p>{text.paired}</p>{/if}
  {:else}<p>{manifest ? wb.text.exportNoFiles : text.noManifest}</p>{/if}
</section>
<style>
  section { border-block: 1px solid var(--line); }
  .heading, p, small { color: var(--fg-2); font-size: var(--text-xs); }
  .heading { display:flex; justify-content:space-between; padding:9px 0 4px; }
  li { display:grid; align-items:center; grid-template-columns:16px minmax(0,1fr) auto; gap:10px; padding:8px 0; }
  li + li { border-top:1px solid var(--line-soft); }
  strong, code { display:block; overflow-wrap:anywhere; }
  code { font: var(--text-xs)/1.5 var(--font-mono); color:var(--fg-2); }
  small {font-variant-numeric:tabular-nums;} p {margin:6px 0 10px;}
</style>