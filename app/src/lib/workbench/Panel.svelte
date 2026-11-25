<script lang="ts">
  import { FileArchive, Send } from '@lucide/svelte';
  import Review from './Review.svelte';
  import RunPanel from './RunPanel.svelte';
  import type { Surface, WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const panes: Surface[] = ['lanes', 'review', 'log'];
  const tabs: HTMLButtonElement[] = [];
  const panel = $props.id();

  function onkeydown(event: KeyboardEvent) {
    const index = panes.indexOf(wb.pane);
    const last = panes.length - 1;
    const next = event.key === 'ArrowRight' ? (index === last ? 0 : index + 1)
      : event.key === 'ArrowLeft' ? (index === 0 ? last : index - 1)
      : event.key === 'Home' ? 0 : event.key === 'End' ? last : null;
    if (next === null || event.isComposing) return;
    event.preventDefault();
    wb.pane = panes[next] ?? 'lanes';
    tabs[next]?.focus();
  }
</script>

<aside class="flex min-h-0 min-w-0 flex-col border-l border-line bg-surface" aria-label={wb.text.thisJob}>
  <header class="panel-nav">
    <div class="tabs" role="tablist" aria-label={wb.text.thisJob}>
      {#each panes as pane, index (pane)}
        <button bind:this={tabs[index]} type="button" role="tab" id={`${panel}-${pane}`}
          aria-controls={`${panel}-${pane}-panel`} aria-selected={wb.pane === pane} tabindex={wb.pane === pane ? 0 : -1}
          onclick={() => (wb.pane = pane)} {onkeydown}>
          {wb.text[pane]}
          {#if pane === 'lanes' && wb.run?.batches.size}<span class="tabular subtle">{wb.number(wb.run.batches.size)}</span>{/if}
          {#if pane === 'review' && wb.run?.result?.stats.failed_entries}
            <span class="tabular warning-text">{wb.number(wb.run.result.stats.failed_entries)}</span>
          {/if}
        </button>
      {/each}
    </div>
    {#if wb.job}
      <div class="actions">
        <button type="button" class="icon-control quiet" aria-label={wb.text.export} title={wb.text.export} onclick={() => wb.open('export')}>
          <FileArchive size={16} strokeWidth={1.5} />
        </button>
        {#if !wb.job.is_example && !wb.job.is_mock}
          <button type="button" class="icon-control quiet" aria-label={wb.text.publish} title={wb.text.publish} onclick={() => wb.open('publish')}>
            <Send size={15} strokeWidth={1.5} />
          </button>
        {/if}
      </div>
    {/if}
  </header>
  {#each panes as pane (pane)}
    <div id={`${panel}-${pane}-panel`} role="tabpanel" aria-labelledby={`${panel}-${pane}`} hidden={wb.pane !== pane}
      class="panel-body pane-scroll" tabindex={wb.pane === pane ? 0 : -1}>
      {#if wb.pane === pane}
        {#if pane === 'review'}
          {#if wb.job && wb.liveId !== wb.job.id}
            {#key wb.job.id}<Review {wb} job={wb.job} />{/key}
          {:else}
            <p class="factline">{wb.job ? wb.text.reviewDuringRun : wb.text.noJob}</p>
          {/if}
        {:else}
          {#key wb.jobId}<RunPanel {wb} log={pane === 'log'} />{/key}
        {/if}
      {/if}
    </div>
  {/each}
</aside>

<style>
  .panel-nav { display: flex; min-height: 44px; flex: none; align-items: stretch; gap: 4px; padding-inline: 8px; border-bottom: 1px solid var(--line); overflow: auto hidden; }
  .tabs { display: flex; min-width: max-content; align-items: stretch; gap: 4px; }
  .tabs button { display: inline-flex; align-items: center; gap: 4px; padding: 0 8px; border-bottom: 2px solid transparent; font-weight: 600; color: var(--fg-muted); }
  .tabs button:hover, .tabs button[aria-selected='true'] { color: var(--fg); }
  .tabs button[aria-selected='true'] { border-color: var(--cream); }
  .tabs button:focus-visible { outline-offset: -2px; }
  .panel-nav .actions { flex-shrink: 0; margin-inline-start: auto; gap: 2px; }
  .panel-body { flex: 1; padding: 12px 16px; }
  .panel-body:focus-visible { outline-offset: -2px; }
  @media (max-width: 800px) {
    .panel-body { padding: 8px; }
    .tabs button { padding-inline: 4px; }
    .panel-nav .icon-control { width: 28px; }
  }
</style>
