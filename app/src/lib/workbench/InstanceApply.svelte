<script lang="ts">
  import { Check, FolderInput, TriangleAlert, Undo2 } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import Notice from './Notice.svelte';
  import { applyCopy } from './applyCopy';
  import type { Job } from './ipc';
  import type { WorkbenchState } from './state.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  const text = $derived(applyCopy(wb.locale));
  const entry = $derived(wb.applies.get(job.id));
  const view = $derived(entry.state);
  const applied = $derived(view?.applied ?? null);
  const busy = $derived(entry.busy !== null);
  const running = $derived(view?.game === 'running');
  // Offered when options.txt says another language; on unless the person turns it off.
  const switching = $derived(Boolean(view?.can_enable && view.language !== job.target));
  let language = $state(true);

  $effect(() => {
    const id = job.id;
    untrack(() => void wb.applies.load(id));
  });

  function apply(gameClosed = false) {
    // Applying again keeps the language choice the first apply made.
    const switchLanguage = applied ? applied.language !== null : switching && language;
    void wb.applies.apply(job.id, { language: switchLanguage, gameClosed });
  }
  function undo(gameClosed = false) {
    void wb.applies.undo(job.id, { gameClosed });
  }
  function focus(node: HTMLElement) {
    node.focus();
  }
  // Brand names of the global datapack loaders the app puts the pack in.
  function loaderName(folder: string) {
    if (folder.includes('openloader')) return 'OpenLoader';
    if (folder.includes('paxi')) return 'Paxi';
    return 'Global Packs';
  }
</script>

{#if !view}
  {#if entry.loading}<p class="factline" role="status">{text.checking}</p>{/if}
  {#if entry.error}<Notice text={wb.text} notice={{ title: 'error', detail: entry.error }} />{/if}
{:else if view.blocked !== 'example' && view.blocked !== 'map' && view.blocked !== 'zip' && view.blocked !== 'not_completed'}
  <section class="record-card apply" aria-label={text.title}>
    {#if applied}
      <Check size={18} strokeWidth={1.5} class="ok-text shrink-0" aria-hidden="true" />
      <div class="body">
        <p class="head"><strong>{text.applied}</strong><small>{wb.date(applied.applied_ms)}</small></p>
        <p class="factline">
          {#if applied.resource_pack}<span>{applied.enabled ? text.packOn : text.packInGame}</span>{/if}
          {#if applied.created}<span>{text.created} <strong>{wb.number(applied.created)}</strong></span>{/if}
          {#if applied.replaced}<span>{text.replaced} <strong>{wb.number(applied.replaced)}</strong></span>{/if}
          {#if applied.language}<span>{text.gameLanguage} {wb.languageName(applied.language)}</span>{/if}
          {#if applied.datapack?.place === 'loader'}<span>{text.datapackLoader.replace('{loader}', loaderName(applied.datapack.folder))}</span>
          {:else if applied.datapack?.place === 'worlds'}<span>{text.datapackWorlds.replace('{n}', wb.number(applied.datapack.worlds))}</span>
          {:else if applied.datapack?.place === 'manual'}<span class="warning-text">{text.datapackManual}</span>{/if}
        </p>
        {#if applied.resource_pack}<code class="path" title={applied.resource_pack}>resourcepacks/{applied.resource_pack}</code>{/if}
        {#if applied.behind}<p class="factline warning-text">{text.behind}</p>{/if}
      </div>
      <div class="buttons">
        {#if applied.behind}
          <button type="button" class="control" disabled={busy || running} onclick={() => apply()}>{entry.busy === 'apply' ? text.applying : text.reapply}</button>
        {/if}
        <button type="button" class="control" disabled={busy || running} onclick={() => undo()}>
          <Undo2 size={14} strokeWidth={1.5} aria-hidden="true" />{entry.busy === 'undo' ? text.undoing : text.undo}
        </button>
      </div>
    {:else}
      <FolderInput size={18} strokeWidth={1.5} class="text-cream shrink-0" aria-hidden="true" />
      <div class="body">
        <p class="head"><strong>{text.title}</strong></p>
        {#if view.blocked}
          <p class="factline">{view.blocked === 'moved' ? text.moved : text.noInstance}</p>
        {:else}
          <p class="factline">
            {#if view.instance}<bdi class="name">{view.instance}</bdi>{/if}
            <code>resourcepacks/</code>
            {#if view.other_job}<span class="warning-text">{text.otherJob}</span>{/if}
          </p>
          {#if switching}
            <label class="check-label language">
              <input type="checkbox" bind:checked={language} disabled={busy} />
              <span>{text.gameLanguage} {wb.languageName(view.language ?? 'en_us')} → {wb.languageName(job.target)}</span>
            </label>
          {/if}
          {#if entry.kept != null}
            <p class="factline" role="status">
              <span>{text.undone}</span>
              {#if entry.kept}<span class="warning-text">{text.kept} {wb.number(entry.kept)}</span>{/if}
            </p>
          {/if}
        {/if}
      </div>
      {#if !view.blocked}
        <div class="buttons">
          <button type="button" class="control" disabled={busy || running || view.other_job} onclick={() => apply()}>
            {entry.busy === 'apply' ? text.applying : text.apply}
          </button>
        </div>
      {/if}
    {/if}
    {#if running}
      <div class="row warning-text" role="status">
        <TriangleAlert size={14} strokeWidth={1.5} aria-hidden="true" />
        <span>{text.running}</span>
        <button type="button" class="control quiet" disabled={entry.loading || busy} onclick={() => wb.applies.load(job.id)}>{text.recheck}</button>
      </div>
    {/if}
    {#if entry.ask}
      <div class="row" role="group" aria-label={text.closedQuestion}>
        <span>{text.closedQuestion}</span>
        <button type="button" class="control" {@attach focus} onclick={() => entry.ask === 'undo' ? undo(true) : apply(true)}>
          {entry.ask === 'undo' ? text.closedUndo : text.closedApply}
        </button>
        <button type="button" class="control quiet" onclick={() => wb.applies.dismiss(job.id)}>{wb.text.cancel}</button>
      </div>
    {/if}
    {#if entry.error}
      <div class="row"><Notice text={wb.text} notice={{ title: 'error', detail: entry.error }} /></div>
    {/if}
  </section>
{/if}

<style>
  .apply { display: grid; grid-template-columns: 18px minmax(0, 1fr) auto; align-items: start; gap: 8px 12px; }
  .body { display: grid; gap: 4px; min-width: 0; }
  .head { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 8px; }
  .head small { color: var(--fg-2); font-size: var(--text-xs); }
  .name { overflow-wrap: anywhere; color: var(--fg-2); }
  code { color: var(--fg-2); font-family: var(--font-mono); font-size: var(--text-xs); overflow-wrap: anywhere; }
  .language { color: var(--fg-2); font-size: var(--text-xs); cursor: pointer; }
  .buttons { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 4px; }
  .row { grid-column: 1 / -1; display: flex; flex-wrap: wrap; align-items: center; gap: 8px; font-size: var(--text-xs); }
  .row > :global(.notice) { flex: 1; }
</style>
