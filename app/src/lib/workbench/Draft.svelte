<script lang="ts">
  import { ArrowRight, Check, Folder, FolderOpen, ScanLine } from '@lucide/svelte';
  import { basename } from './ipc';
  import { estimate, type WorkbenchState } from './state.svelte';

  let { wb, confirmation = false }: { wb: WorkbenchState; confirmation?: boolean } = $props();
  let cost = $derived(estimate(wb.checked));
  const choices = $props.id();
  const languages = [
    ['en_us', 'English (US)'], ['ko_kr', '한국어'], ['ja_jp', '日本語'], ['zh_cn', '简体中文'], ['zh_tw', '繁體中文'],
    ['de_de', 'Deutsch'], ['es_es', 'Español'], ['fr_fr', 'Français'], ['pt_br', 'Português (Brasil)'], ['ru_ru', 'Русский'],
  ];
</script>

<div class="stack">
  {#if wb.folder}
    <div class="record-card flex min-w-0 items-start gap-3">
      <Folder class="mt-0.5 shrink-0 text-cream" size={19} strokeWidth={1.5} />
      <div class="min-w-0 flex-1">
        <strong class="block truncate name-original" title={wb.folder}>{basename(wb.folder)}</strong>
        <p class="mono text-xs subtle">{wb.folder}</p>
        {#if wb.example}<span class="badge mt-1">{wb.text.example}</span>{/if}
      </div>
      <button type="button" class="icon-control quiet" title={wb.text.chooseFolder} aria-label={wb.text.chooseFolder}
        disabled={wb.attaching || wb.scanning} onclick={() => wb.attach()}><FolderOpen size={17} strokeWidth={1.5} /></button>
    </div>
    <div class="language-pair">
      <label class="field-label">
        {wb.text.sourceLocale}
        <input class="field mono" list={choices} bind:value={wb.source} spellcheck="false" autocomplete="off" disabled={wb.scanning} />
      </label>
      <ArrowRight class="mb-2.5 text-fg-muted" size={14} strokeWidth={1.5} aria-hidden="true" />
      <label class="field-label">
        {wb.text.targetLocale}
        <input class="field mono" list={choices} bind:value={wb.target} spellcheck="false" autocomplete="off" disabled={wb.scanning} />
      </label>
      <datalist id={choices}>
        {#each languages as [code, label] (code)}<option value={code}>{label}</option>{/each}
      </datalist>
    </div>
    {#if !wb.validPair}<p class="text-xs danger-text" role="status">{wb.text.invalidPair}</p>{/if}
    {#if wb.checked}
      <div class="record-card stack">
        <div class="flex items-center gap-2 font-semibold">
          <Check size={16} strokeWidth={1.5} class="ok-text" />{wb.text.scanned}
        </div>
        <p class="factline">
          {#if wb.checked.minecraft_version}<span>MC <strong>{wb.checked.minecraft_version}</strong></span>{/if}
          <span>{wb.text.files} <strong>{wb.number(wb.checked.files)}</strong></span>
          <span>{wb.text.strings} <strong>{wb.number(wb.checked.entries)}</strong></span>
          <span>{wb.text.existing} <strong>{wb.number(wb.checked.existing)}</strong></span>
        </p>
        {#if !wb.checked.entries}<p class="warning-text" role="status">{wb.text.emptyScan}</p>{/if}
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
      <div class="actions justify-between">
        <p class="factline">
          {#if wb.settings?.translate_model}
            <span class="mono" title={wb.settings.translate_model}>{wb.settings.translate_model}</span>
            <span>{#if cost}{wb.text.estimate} <strong>{wb.money(cost.low)}{#if cost.high !== cost.low}–{wb.money(cost.high)}{/if}</strong>{:else}{wb.text.noEstimate}{/if}</span>
          {:else}
            <span>{wb.text.noModel}</span>
          {/if}
        </p>
        <div class="actions">
          <button class="control quiet" type="button" onclick={() => wb.scanSelected()}>{wb.text.refresh}</button>
          {#if !confirmation}
            {#if !wb.settings?.translate_model}
              <button class="control primary" type="button" onclick={() => wb.open('models')}>{wb.text.models}</button>
            {:else if wb.checked.entries && !wb.live}
              <button class="control primary" type="button" onclick={() => wb.open('start')}>{wb.text.start}<ArrowRight size={15} strokeWidth={1.5} /></button>
            {/if}
          {/if}
        </div>
      </div>
    {:else}
      <div class="actions">
        <button class="control primary" type="button" disabled={wb.scanning || wb.attaching || !wb.validPair} onclick={() => wb.scanSelected()}>
          <ScanLine size={16} strokeWidth={1.5} />{wb.scanning ? wb.text.scanning : wb.text.scan}
        </button>
      </div>
    {/if}
  {:else}
    <div class="record-card flex flex-wrap items-center justify-between gap-3">
      <span class="flex items-center gap-2 subtle"><Folder size={16} strokeWidth={1.5} />{wb.text.noFolder}</span>
      <button type="button" class="control primary" disabled={wb.attaching} onclick={() => wb.attach()}>{wb.text.chooseFolder}</button>
    </div>
  {/if}
</div>

<style>
  .language-pair { display: grid; align-items: end; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); gap: 8px; }
</style>
