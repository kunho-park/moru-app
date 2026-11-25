<script lang="ts">
  import { PanelRightClose, PanelRightOpen, TriangleAlert } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import ExportReceipt from './ExportReceipt.svelte';
  import PublicationPanel from './PublicationPanel.svelte';
  import Review from './Review.svelte';
  import RunPanel from './RunPanel.svelte';
  import TermDesk from './TermDesk.svelte';
  import type { Surface, WorkbenchState } from './state.svelte';
  import { laneActivity } from './laneFiles.svelte';
  import { laneCopy } from './laneCopy';
  import { termCopy } from './termCopy';
  import { TermRecord } from './termRecord.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const panes: Surface[] = ['lanes', 'terms', 'review', 'log', 'publish'];
  const panel = $props.id();
  let labels = $derived(laneCopy(wb.locale));
  let publishing = $state(false);
  let aside = $state<HTMLElement>();
  let toggleButton = $state<HTMLButtonElement>();
  let activity = $derived(laneActivity(wb.run?.workers.rows));
  let counts = $derived(wb.reviewDesk?.loaded ? wb.reviewDesk.counts : null);
  let failures = $derived(counts?.failed ?? wb.run?.result?.stats.failed_entries ?? wb.run?.failures ?? null);
  // The term conversation loads with the job, so its tab can count open questions.
  let terms = $derived(new TermRecord(wb.client, wb.jobId, wb.run));
  let termText = $derived(termCopy(wb.locale));
  let termCount = $derived(terms.live ? terms.waiting.length : terms.unanswered);
  $effect(() => {
    const record = terms;
    untrack(() => void record.load());
  });
  // A narrow window keeps the conversation's width: the open panel floats over it.
  let drawer = $derived(wb.narrow && !wb.inspectorCollapsed && wb.pane !== 'review');
  // Review opens on a settled job only; a running one keeps its lanes and pause.
  let enabled = $derived(panes.filter(pane => pane !== 'review' || wb.reviewDesk));

  function activate(pane: Surface) {
    if (!publishing && enabled.includes(pane)) wb.pane = pane;
  }

  function onkeydown(event: KeyboardEvent) {
    const index = enabled.indexOf(wb.pane);
    const last = enabled.length - 1;
    const next = event.key === 'ArrowRight' ? (index >= last ? 0 : index + 1)
      : event.key === 'ArrowLeft' ? (index <= 0 ? last : index - 1)
      : event.key === 'Home' ? 0 : event.key === 'End' ? last : null;
    if (next === null || event.isComposing || publishing) return;
    event.preventDefault();
    activate(enabled[next] ?? 'lanes');
    document.getElementById(`${panel}-${wb.pane}`)?.focus();
  }

  async function toggle() {
    wb.toggleInspector();
    if (!drawer) return;
    await tick();
    document.getElementById(`${panel}-${wb.pane}`)?.focus();
  }

  function closeDrawer(event: Event) {
    if (!drawer || !(event.target instanceof Element) || aside?.contains(event.target) || event.target.closest('dialog')) return;
    wb.toggleInspector();
  }

  function escape(event: KeyboardEvent) {
    if (!drawer || event.key !== 'Escape' || event.defaultPrevented || !aside?.contains(document.activeElement)) return;
    event.preventDefault();
    wb.toggleInspector();
    void tick().then(() => toggleButton?.focus());
  }
</script>

<svelte:window onpointerdown={closeDrawer} onkeydown={escape} />

<aside bind:this={aside} class={['flex min-h-0 min-w-0 flex-col border-l border-line bg-surface', { drawer }]} aria-label={wb.text.thisJob}>
  <header class={['panel-nav', { collapsed: wb.inspectorCollapsed }]}>
    {#if !wb.inspectorCollapsed}
      <div class="links">
        <div class="tabs" role="tablist" aria-label={wb.text.thisJob}>
          {#each panes as pane (pane)}
            {@const locked = !enabled.includes(pane)}
            <button type="button" role="tab" id={`${panel}-${pane}`} class={{ publish: pane === 'publish' }}
              aria-controls={`${panel}-${pane}-panel`} aria-selected={wb.pane === pane} tabindex={wb.pane === pane ? 0 : -1}
              disabled={locked || (publishing && pane !== 'publish')} title={locked ? (wb.job ? wb.text[wb.jobStatus(wb.job)] : wb.text.noJob) : undefined}
              onclick={() => activate(pane)} {onkeydown}>
              {wb.text[pane]}
              {#if pane === 'lanes' && activity.active.size}
                <span class="tab-count">{wb.number(activity.active.size)}</span>
              {:else if pane === 'review' && wb.reviewIssues !== null}
                <span class={['tab-count', { 'warning-text': wb.reviewIssues > 0 }]} title={counts ? wb.text.review : wb.text.entry_failed}>{wb.number(wb.reviewIssues)}</span>
              {:else if pane === 'terms' && termCount}
                <span class={['tab-count', { 'warning-text': !terms.live }]} title={terms.live ? termText.waitingQuestions : termText.unansweredQuestions}>{wb.number(termCount)}</span>
              {/if}
            </button>
          {/each}
        </div>
        <button type="button" class="export" aria-haspopup="dialog" disabled={!wb.job || wb.job.state !== 'completed' || publishing}
          onclick={() => wb.open('export')}>{wb.text.export}</button>
      </div>
    {/if}
    <button type="button" class="icon-control quiet toggle" bind:this={toggleButton} aria-expanded={!wb.inspectorCollapsed} aria-controls={`${panel}-content`}
      aria-label={wb.inspectorCollapsed ? labels.expand : labels.collapse} title={wb.inspectorCollapsed ? labels.expand : labels.collapse}
      onclick={toggle}>
      {#if wb.inspectorCollapsed}<PanelRightOpen size={16} strokeWidth={1.5} />{:else}<PanelRightClose size={16} strokeWidth={1.5} />{/if}
    </button>
  </header>
  <div id={`${panel}-content`} class="panel-content" hidden={wb.inspectorCollapsed}>
    {#if !wb.inspectorCollapsed && wb.pane === 'review' && wb.job && wb.exportHandoffId === wb.job.id}
      <div class="export-handoff">
        {#key wb.job.id}<ExportReceipt {wb} job={wb.job} dismiss={() => { wb.exportHandoffId = null; document.getElementById(`${panel}-review`)?.focus(); }} />{/key}
      </div>
    {/if}
    {#each panes as pane (pane)}
      <div id={`${panel}-${pane}-panel`} role="tabpanel" aria-labelledby={`${panel}-${pane}`} hidden={wb.pane !== pane}
        class={['panel-body pane-scroll', { reviewing: pane === 'review' }]} tabindex={wb.pane === pane ? 0 : -1}>
        {#if wb.pane === pane}
          {#if pane === 'review'}
            {#if wb.job && wb.reviewDesk}{#key wb.job.id}<Review {wb} job={wb.job} />{/key}{/if}
          {:else if pane === 'publish'}
            <div class="publication">
              {#key wb.jobId}<PublicationPanel {wb} job={wb.job} close={() => activate('lanes')} bind:busy={publishing} />{/key}
            </div>
          {:else if pane === 'terms'}
            {#key terms}<TermDesk {wb} record={terms} />{/key}
          {:else}
            {#key wb.jobId}<RunPanel {wb} {activity} log={pane === 'log'} />{/key}
          {/if}
        {/if}
      </div>
    {/each}
    {#if wb.pane === 'lanes' && (failures || counts?.warning)}
      <div class="findings">
        <TriangleAlert size={14} strokeWidth={1.5} class="warning-text" />
        {#if wb.reviewDesk}
          <button title={wb.text.reviewOpen} type="button" onclick={() => wb.doCommand('review')}>{@render findings()}</button>
        {:else}
          <span>{@render findings()}</span>
        {/if}
      </div>
    {/if}
  </div>
</aside>

{#snippet findings()}
  {wb.text.entry_failed} {wb.number(failures ?? 0)}{counts ? ` · ${wb.text.warning} ${wb.number(counts.warning)}` : ''}
{/snippet}

<style>
  aside { container-type: inline-size; }
  .drawer { position: absolute; z-index: 4; inset-block: 0; inset-inline-end: 0; width: min(var(--app-panel), calc(100% - 64px)); box-shadow: var(--shadow-pop); }
  .panel-nav { display: flex; min-height: 44px; flex: none; align-items: center; gap: 4px; padding-inline: 12px 8px; border-bottom: 1px solid var(--line); }
  .panel-nav.collapsed { justify-content: center; padding: 0; }
  .links { display: flex; flex: 1; align-self: stretch; flex-wrap: wrap; min-width: 0; column-gap: 2px; }
  .tabs { display: contents; }
  .links button { display: inline-flex; align-items: center; gap: 5px; white-space: nowrap; min-height: 32px; padding: 0 7px; border-bottom: 2px solid transparent; font-weight: 550; color: var(--fg-muted); }
  .links .publish { order: 2; }
  .links .export { order: 1; }
  .links button:hover:not(:disabled), .links button[aria-selected='true'] { color: var(--fg); }
  .links button[aria-selected='true'] { border-color: var(--cream); }
  .links button:disabled { color: var(--fg-subtle); }
  .links button:focus-visible, .panel-body:focus-visible { outline: 2px solid var(--cream); outline-offset: -2px; }
  .toggle { margin-inline-start: auto; }
  .tab-count, .findings { font-size: var(--text-xs); color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .tab-count.warning-text { color: var(--warn); }
  .panel-content:not([hidden]), .panel-body.reviewing:not([hidden]) { display: flex; flex-direction: column; min-height: 0; }
  .panel-content, .panel-body { flex: 1; min-width: 0; }
  .panel-body.reviewing { overflow: hidden; }
  .export-handoff { flex:none; padding:8px 12px; border-bottom:1px solid var(--line-soft); }
  .publication { display: grid; gap: 12px; padding: 14px 16px; }
  .findings { flex: none; display: flex; gap: 8px; align-items: center; border-top: 1px solid var(--line); padding: 8px 16px; }
  .findings button:hover { text-decoration: underline; }
  @container (max-width: 340px) {
    .panel-nav { padding-inline: 5px; column-gap: 0; }
    .links { column-gap: 0; }
    .links button { padding-inline: 4px; }
    .toggle { width: 27px; }
  }
</style>
