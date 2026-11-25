<script lang="ts">
  import { ArrowRight, Check, Folder, FolderOpen, ScanLine } from '@lucide/svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import StartControls from './StartControls.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let busy = $derived(wb.attaching || wb.scanning || Boolean(wb.live));
  const choices = $props.id();
  const languages = [
    ['en_us', 'English (US)'], ['ko_kr', '한국어'], ['ja_jp', '日本語'], ['zh_cn', '简体中文'], ['zh_tw', '繁體中文'],
    ['de_de', 'Deutsch'], ['es_es', 'Español'], ['fr_fr', 'Français'], ['pt_br', 'Português (Brasil)'], ['ru_ru', 'Русский'],
  ];
</script>

<div class="stack" tabindex="-1" data-translation-draft>
  {#if wb.folder}
    <div class="record-card flex min-w-0 items-start gap-3">
      <Folder class="mt-0.5 shrink-0 text-cream" size={19} strokeWidth={1.5} />
      <div class="min-w-0 flex-1">
        <strong class="block truncate name-original" title={wb.folder}>{wb.folderName}</strong>
        <p class="mono text-xs subtle">{wb.folder}</p>
        {#if wb.example}<span class="badge mt-1">{wb.text.example}</span>{/if}
      </div>
      <button type="button" class="icon-control quiet" title={wb.text.installedPacks} aria-label={wb.text.installedPacks}
        disabled={busy} onclick={() => wb.open('folder')}><FolderOpen size={17} strokeWidth={1.5} /></button>
    </div>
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
        {#each languages as [code, label] (code)}<option value={code}>{label}</option>{/each}
      </datalist>
    </div>
    {#if !wb.validPair}<p class="text-xs danger-text" role="status">{wb.text.invalidPair}</p>{/if}
    {#if wb.checked}
      <div class="record-card stack">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <span class="flex items-center gap-2 font-semibold"><Check size={16} strokeWidth={1.5} class="ok-text" />{wb.text.scanned}</span>
          <button class="control quiet" type="button" disabled={busy} onclick={() => wb.scanSelected()}>{wb.text.refresh}</button>
        </div>
        <p class="factline">
          {#if wb.checked.minecraft_version}<span>MC <strong>{wb.checked.minecraft_version}</strong></span>{/if}
          <span>{wb.text.files} <strong>{wb.number(wb.checked.files)}</strong></span>
          <span>{wb.text.strings} <strong>{wb.number(wb.checked.entries)}</strong></span>
          <span>{wb.text.existing} <strong>{wb.number(wb.checked.existing)}</strong></span>
        </p>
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
      {#if wb.checked.entries > wb.checked.existing}
        <StartControls {wb} />
      {/if}
    {:else}
      <div class="actions">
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
  .language-pair { display: grid; align-items: end; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); gap: 8px; }
</style>
