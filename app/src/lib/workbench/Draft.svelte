<script lang="ts">
  import { ArrowRight, Check, Circle, CircleDot, FolderOpen, RefreshCw } from '@lucide/svelte';
  import { tick } from 'svelte';
  import AnvilMark from './AnvilMark.svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import PackMark from './PackMark.svelte';
  import { gameLocales } from './copy';
  import { shownPath } from './ipc';
  import { mapText } from './mapCopy';
  import MapFacts from './MapFacts.svelte';
  import { packFacts } from './launcherCopy';
  import type { WorkbenchState } from './state.svelte';

  type Side = 'source' | 'target';
  let { wb }: { wb: WorkbenchState } = $props();
  let busy = $derived(wb.attaching || wb.scanning || Boolean(wb.live));
  let instance = $derived(wb.selectedInstance);
  let name = $derived(instance?.name ?? wb.folderName);
  let facts = $derived(packFacts(instance));
  let hasAttachedMessage = $derived(wb.thread.entries.some(entry => entry.kind === 'user'));
  const id = $props.id();
  const languages = Object.keys(gameLocales);

  // A pack still waiting for its check (after a reload, a new pair or a new translation model) is checked once by itself.
  $effect(() => {
    if (wb.checkDue && wb.validPair && !wb.scanning && !wb.attaching && !wb.live && wb.connection === 'connected') void wb.scanSelected();
  });

  async function choose(side: Side, code: string) {
    wb[side] = code;
    if (code) return;
    // 직접 입력 opens an empty code field.
    await tick();
    document.getElementById(`${id}-${side}`)?.focus();
  }
</script>

{#snippet language(side: Side, label: string)}
  {@const code = wb.pair[side]}
  {@const listed = Object.hasOwn(gameLocales, code)}
  <div class="language">
    <label class="field-label">
      {label}
      <select class="field" value={listed ? code : ''} disabled={busy} onchange={event => choose(side, event.currentTarget.value)}>
        {#each languages as value (value)}<option {value}>{wb.languageName(value)} · {value}</option>{/each}
        <option value="">{wb.text.otherLocale}</option>
      </select>
    </label>
    {#if !listed}
      <input id={`${id}-${side}`} class="field mono" value={wb[side]} aria-label={`${label} · ${wb.text.localeCode}`} placeholder={wb.text.localeCode}
        spellcheck="false" autocomplete="off" disabled={busy} onchange={event => (wb[side] = event.currentTarget.value)} />
    {/if}
  </div>
{/snippet}

<div class="stack" tabindex="-1" data-translation-draft>
  {#if wb.folder}
    {#if !hasAttachedMessage}
      <div class="attach-bubble">
        <div class="pack-file">
          {#if instance?.icon}<img class="pack-icon" src={instance.icon} alt="" />{:else}<PackMark {name} />{/if}
          <div class="min-w-0">
            <b class="name-original">{name}</b>
            <small class="pack-path mono" title={shownPath(wb.folder)}><bdi dir="ltr">{shownPath(wb.folder)}</bdi></small>
          </div>
        </div>
      </div>
    {/if}
    <div class="byline"><AnvilMark class="h-3.5 w-4 text-cream" />moru</div>
    <div class="scan-steps">
      <div class="step">
        <Check aria-hidden="true" /><b>{wb.text.folder}</b><span><bdi class="name-original">{name}</bdi>{facts ? ` · ${facts}` : ''}</span>
        <button type="button" class="control quiet" disabled={busy} onclick={() => wb.open('folder')}><FolderOpen size={15} strokeWidth={1.5} aria-hidden="true" />{wb.text.changePack}</button>
      </div>
      {#if wb.checked}
        <div class="step">
          <Check aria-hidden="true" /><b>{wb.text.scanned}</b><span>{wb.checked.map ? `${mapText(wb.locale).regions} ${wb.number(wb.checked.map.regions)}` : `${wb.text.files} ${wb.number(wb.checked.files)}`} · {wb.text.strings} {wb.number(wb.checked.entries)}</span>
          <button type="button" class="control quiet" disabled={busy} onclick={() => wb.scanSelected()}><RefreshCw size={14} strokeWidth={1.5} aria-hidden="true" />{wb.text.refresh}</button>
        </div>
        <div class="step"><Check aria-hidden="true" /><b>{wb.text.existing}</b><span>{wb.number(wb.checked.existing)} · {wb.text.pending} {wb.number(wb.checked.pending)}</span></div>
      {:else if wb.scanning}
        <div class="step" role="status"><CircleDot class="active" aria-hidden="true" /><b>{wb.text.scanning}</b></div>
      {:else}
        <div class="step to-check">
          <Circle class="waiting" aria-hidden="true" />
          <button type="button" class="control primary" disabled={busy || !wb.validPair} onclick={() => wb.checkPack()}>{wb.text.scan}</button>
        </div>
      {/if}
      <details class="pair-details">
        <summary>{#if wb.validPair}{wb.languagePair(wb.pair)}{:else}<span class="warning-text">{wb.text.invalidPair}</span>{/if}</summary>
        <div class="language-pair">
          {@render language('source', wb.text.sourceLocale)}
          <ArrowRight class="pair-arrow" size={14} strokeWidth={1.5} aria-hidden="true" />
          {@render language('target', wb.text.targetLocale)}
        </div>
      </details>
    </div>
    {#if wb.checked}
      {#if !wb.checked.entries}
        <p class="warning-text" role="status">{wb.text.emptyScan}</p>
      {:else if !wb.checked.pending}
        <p class="ok-text" role="status">{wb.text.allTranslated}</p>
      {/if}
      {#if wb.checked.map}<MapFacts {wb} map={wb.checked.map} />{/if}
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
      {#if wb.checked.hardcoded?.length}
        {@const strings = wb.checked.hardcoded.reduce((sum, mod) => sum + mod.count, 0)}
        <p class="factline warning-text">{wb.text.hardcoded.replace('{n}', wb.number(strings)).replace('{m}', wb.number(wb.checked.hardcoded.length))}</p>
      {/if}
      <!-- The start row (or moru.gg's card) is pinned by the conversation above the composer. -->
      {#if wb.live && !wb.liveId}<p class="factline" role="status">{wb.text.starting}</p>{/if}
    {/if}
  {:else}
    <LauncherPicker {wb} compact onSelect={() => wb.checkPack()} />
  {/if}
</div>

<style>
  .attach-bubble { justify-self:end; align-self:flex-end; width:fit-content; max-width:100%; margin-left:auto; padding:9px; border-radius:var(--radius-card); border:1px solid var(--line); background:var(--surface); }
  .pack-file { display:flex; align-items:center; gap:10px; min-width:0; padding:9px; background:var(--bg-deep); border:1px solid var(--line); border-radius:var(--radius-control); }
  .pack-icon { width:34px; height:34px; flex:none; border-radius:var(--radius-control); object-fit:cover; }
  .pack-file small,.pack-file b { display:block; overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }
  .pack-file small { max-width:36ch; font-size:var(--text-xs); color:var(--fg-muted); }
  /* Long paths lose their start, never the pack folder at the end. */
  .pack-path { direction:rtl; text-align:left; }
  .byline,.step { display:flex; align-items:center; gap:8px; }
  .byline { margin-top:6px; color:var(--fg-2); }
  .scan-steps { border:1px solid var(--line); border-radius:var(--radius-card); }
  .step { min-height:44px; padding:0 4px 0 11px; font-size:var(--text-xs); }
  .step + .step,.pair-details { border-top:1px solid var(--line-soft); }
  .step > :global(svg) { width:14px; height:14px; color:var(--sage); flex:none; }
  .step > :global(svg.active) { color:var(--cream); }
  .step > :global(svg.waiting) { color:var(--fg-faint); }
  .step b { flex:none; }
  .step span { min-width:0; color:var(--fg-muted); overflow:hidden; white-space:nowrap; text-overflow:ellipsis; }
  .step .control { margin-inline-start:auto; flex:none; min-height:44px; }
  .step.to-check { padding-block:6px; }
  .step.to-check .control { margin-inline-start:0; }
  .pair-details summary { padding:13px 11px; color:var(--fg-muted); font-size:var(--text-xs); cursor:pointer; }
  .language-pair { display:grid; grid-template-columns:minmax(0,1fr) auto minmax(0,1fr); align-items:start; gap:8px; padding:0 11px 11px; }
  .language { display:grid; gap:4px; min-width:0; }
  .language-pair :global(.pair-arrow) { margin-top:30px; color:var(--fg-muted); }
</style>
