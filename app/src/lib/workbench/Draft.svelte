<script lang="ts">
  import { ArrowRight, Check, Folder, FolderOpen, ScanLine } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import StartControls from './StartControls.svelte';
  import { gameLocales } from './copy';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let busy = $derived(wb.attaching || wb.scanning || Boolean(wb.live));
  let instance = $derived(wb.selectedInstance);
  let hasAttachedMessage = $derived(wb.thread.entries.some(entry => entry.kind === 'user'));
  const choices = $props.id();
  const languages = Object.keys(gameLocales);
</script>

<div class="stack" tabindex="-1" data-translation-draft>
  {#if wb.folder}
    {#if !hasAttachedMessage}
      <div class="attach-bubble"><div class="pack-file"><Folder size={20}/><div class="min-w-0"><b>{instance?.name ?? wb.folderName}</b><small title={wb.folder}>{wb.folder}</small></div></div></div>
    {/if}
    {#snippet pairControls()}
    <div class="language-pair">
      <label class="field-label">
        {wb.text.sourceLocale}
        <input class="field mono" list={choices} bind:value={wb.source} spellcheck="false" autocomplete="off" disabled={busy} />
      </label>
      <ArrowRight class="mb-2.5 text-fg-muted" size={14} strokeWidth={1.5} aria-hidden="true" />
      <label class="field-label">
        {wb.text.targetLocale}
        <input class="field mono" list={choices} bind:value={wb.target} spellcheck="false" autocomplete="off" disabled={busy} />
      </label>
      <datalist id={choices}>
        {#each languages as code (code)}<option value={code}>{wb.languageName(code)}</option>{/each}
      </datalist>
    </div>
    {/snippet}
    {#if wb.checked}
      <div class="byline"><AnvilMark class="h-3.5 w-4 text-cream"/>moru</div>
      <div class="scan-steps">
        <div class="step"><Check/><b>{wb.text.folder}</b><span>{[instance?.name ?? wb.folderName,instance?.version,instance?.loader].filter(Boolean).join(' · ')}</span><button type="button" title={wb.text.installedPacks} aria-label={wb.text.installedPacks} disabled={busy} onclick={() => wb.open('folder')}><FolderOpen size={15}/></button></div>
        <div class="step"><Check/><b>{wb.text.scanned}</b><span>{wb.text.files} {wb.number(wb.checked.files)} · {wb.text.strings} {wb.number(wb.checked.entries)}</span><button type="button" disabled={busy} onclick={() => wb.scanSelected()}>{wb.text.refresh}</button></div>
        <div class="step"><Check/><b>{wb.text.existing}</b><span>{wb.number(wb.checked.existing)} · {wb.text.pending} {wb.number(wb.checked.entries-wb.checked.existing)}</span></div>
        <details class="pair-details"><summary>{wb.languagePair(wb.pair)}</summary>{@render pairControls()}</details>
      </div>
      <div class="scan-notes">
        {#if !wb.checked.entries}
          <p class="warning-text" role="status">{wb.text.emptyScan}</p>
        {:else if wb.checked.existing === wb.checked.entries}
          <p class="ok-text" role="status">{wb.text.allTranslated}</p>
        {/if}
        {#if wb.checked.unsupported.length}
          <details class="detail-text">
            <summary class="warning-text">{wb.text.unsupported} · {wb.number(wb.checked.unsupported.length)}</summary>
            <ul class="mono mt-1 list-disc pl-4">{#each wb.checked.unsupported as path (path)}<li>{path}</li>{/each}</ul>
          </details>
        {/if}
        {#if wb.checked.manual_review.length}
          <details class="detail-text">
            <summary>{wb.text.manualCandidates} · {wb.number(wb.checked.manual_review.length)}</summary>
            <ul class="mono mt-1 list-disc pl-4">{#each wb.checked.manual_review as row, i (`${i}:${row}`)}<li>{row}</li>{/each}</ul>
          </details>
        {/if}
      </div>
      {#if wb.live && !wb.liveId}
        <p class="factline" role="status">{wb.text.starting}</p>
      {:else if wb.checked.entries > wb.checked.existing}
        <StartControls {wb} />
      {/if}
    {:else}
      {@render pairControls()}
      {#if !wb.validPair}<p class="warning-text" role="status">{wb.text.invalidPair}</p>{/if}
      <div class="actions">
        <button class="control" type="button" disabled={busy} onclick={() => wb.open('folder')}><FolderOpen size={15}/>{wb.text.installedPacks}</button>
        <button class="control primary" type="button" disabled={busy || !wb.validPair} onclick={() => wb.scanSelected()}>
          <ScanLine size={16} strokeWidth={1.5} />{wb.scanning ? wb.text.scanning : wb.text.scan}
        </button>
      </div>
    {/if}
  {:else}
    <LauncherPicker {wb} compact />
  {/if}
</div>

<style>
  .attach-bubble { justify-self:end; align-self:flex-end; width:fit-content; max-width:100%; margin-left:auto; padding:9px; border-radius:var(--radius-card); border:1px solid var(--line); background:var(--surface); }
  .pack-file { display:flex; align-items:center; gap:10px; min-width:0; padding:9px; background:var(--bg-deep); border:1px solid var(--line); border-radius:var(--radius-control); }
  .pack-file small,.pack-file b { display:block; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }
  .pack-file small { max-width:32ch; font:var(--text-xs)/1.45 var(--font-mono); color:var(--fg-muted); }
  .byline,.step { display:flex; align-items:center; gap:8px; }
  .byline { margin-top:6px; color:var(--fg-2); }
  .scan-steps { border:1px solid var(--line); border-radius:var(--radius-card); }
  .step,.pair-details { padding:7px 11px; font-size:var(--text-xs); }
  .step + .step,.pair-details { border-top:1px solid var(--line-soft); }
  .step > :global(svg) { width:14px; height:14px; color:var(--sage); flex:none; }
  .step span { min-width:0; color:var(--fg-muted); overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }
  .step button { margin-inline-start:auto; flex:none; }
  .pair-details summary { cursor:pointer; color:var(--fg-muted); }
  .pair-details[open] summary { margin-bottom:6px; }
  .scan-notes:empty { display:none; }

  .language-pair { display: grid; align-items: end; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); gap: 8px; }
</style>
