<script lang="ts">
  import { Braces, ChevronDown, Cpu, FileArchive, Image, Map, Plus, Search, Send, SlidersHorizontal, User, Wrench, X } from '@lucide/svelte';
  import { tick } from 'svelte';
  import type { Job } from './ipc';
  import PackMark from './PackMark.svelte';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let finding = $state(false);
  let extraTools = $state(false);
  let search = $state('');
  let field = $state<HTMLInputElement>();
  let visible = $derived(wb.jobs.filter((job) => `${jobName(job)} ${job.source} ${job.target} ${job.model}`
    .toLocaleLowerCase().includes(search.trim().toLocaleLowerCase())));
  let current = $derived(visible.filter((job) => job.state === 'running' || job.state === 'paused'));
  let past = $derived(visible.filter((job) => job.state === 'completed' || job.state === 'cancelled'));

  async function toggleSearch() {
    finding = !finding;
    if (finding) { await tick(); field?.focus(); }
    else search = '';
  }
</script>

{#snippet jobRows(jobs: Job[], label: string)}
  {#if jobs.length}
    <h2 class="sidebar-heading"><span>{label}</span><span class="tabular">{wb.number(jobs.length)}</span></h2>
    <ul>
      {#each jobs as job (job.id)}
        <li>
          <button type="button" class="side-action job" aria-current={wb.jobId === job.id ? 'true' : undefined}
            aria-label={`${jobName(job)} · ${wb.text[wb.jobStatus(job)]}`} title={job.modpack} onclick={() => wb.showJob(job.id)}>
            <PackMark name={jobName(job)} />
            <span class="side-label min-w-0">
              <strong class="name-original block truncate text-fg">{jobName(job)}</strong>
              <small class="block truncate subtle">{wb.text[wb.jobStatus(job)]} · {job.target}</small>
            </span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

<nav class={{ compact: wb.pane === 'review' }} aria-label={wb.text.workbench}>
  <div class="new-controls">
    <button class="control new-job" type="button" title={wb.text.newJob} aria-label={wb.text.newJob} onclick={() => wb.newJob()}>
      <Plus size={15} strokeWidth={1.5} /><span class="side-label">{wb.text.newJob}</span>
    </button>
    {#if wb.jobs.length}
      <button type="button" class="icon-control quiet" title={wb.text.searchJobs} aria-label={wb.text.searchJobs}
        aria-expanded={finding} onclick={toggleSearch}><Search size={16} strokeWidth={1.5} /></button>
    {/if}
  </div>
  {#if finding}
    <div class="search-box">
      <input class="field w-full" type="search" bind:this={field} bind:value={search}
        placeholder={wb.text.searchJobs} aria-label={wb.text.searchJobs} />
      <button class="icon-control quiet" type="button" aria-label={wb.text.close} onclick={toggleSearch}><X size={14} /></button>
    </div>
  {/if}
  <div class="pane-scroll flex-1 px-1.5">
    {#if visible.length}
      {@render jobRows(current, wb.text.working)}
      {@render jobRows(past, wb.text.past)}
    {:else}
      <p class="sidebar-heading">{search ? wb.text.noMatches : wb.text.noJobs}</p>
    {/if}
  </div>
  {#if wb.job}
    <div class="sidebar-foot">
      <h2 class="sidebar-heading">{wb.text.thisJob}</h2>
      <button type="button" class="side-action" title={`${wb.text.review} · Ctrl+2`} aria-label={wb.text.review}
        onclick={() => wb.doCommand('review')}><Braces size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.review}</span><kbd class="side-label">Ctrl+2</kbd></button>
      <button type="button" class="side-action" title={`${wb.text.export} · Ctrl+E`} aria-label={wb.text.export}
        onclick={() => wb.open('export')}><FileArchive size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.export}</span><kbd class="side-label">Ctrl+E</kbd></button>
      {#if !wb.job.is_example && !wb.job.is_mock}
        <button type="button" class="side-action" title={`${wb.text.publish} · Ctrl+U`} aria-label={wb.text.publish}
          onclick={() => wb.open('publish')}><Send size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.publish}</span><kbd class="side-label">Ctrl+U</kbd></button>
      {/if}
    </div>
  {/if}
  <div class="sidebar-foot">
    <div class="tool-launch">
      <button type="button" class="side-action" title={wb.text.toolbox} aria-label={wb.text.toolbox}
        onclick={() => wb.open('toolbox')}><Wrench size={16} strokeWidth={1.5} /><span class="side-label">{wb.text.toolbox}</span></button>
      <button type="button" class="icon-control quiet more" aria-label={`${wb.text.pictures} · ${wb.text.world}`} aria-expanded={extraTools}
        onclick={() => (extraTools = !extraTools)}><ChevronDown strokeWidth={1.5} size={14} /></button>
    </div>
    {#if extraTools}
    <button type="button" class="side-action" title={wb.text.pictures} aria-label={wb.text.pictures}
      onclick={() => wb.open('pictures')}><Image size={16} strokeWidth={1.5} /><span class="side-label">{wb.text.pictures}</span></button>
    <button type="button" class="side-action" title={wb.text.world} aria-label={wb.text.world}
      onclick={() => wb.open('world')}><Map size={16} strokeWidth={1.5} /><span class="side-label">{wb.text.world}</span></button>
    {/if}
  </div>
  <div class="sidebar-foot">
    <button type="button" class="side-action" title={wb.text.account} aria-label={wb.text.account}
      onclick={() => wb.open('account')}><User size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.account}</span><small class="side-label truncate subtle">{wb.account?.name ?? wb.text.anonymous}</small></button>
    <button type="button" class="side-action" title={`${wb.text.models} · Ctrl+M`} aria-label={wb.text.models}
      onclick={() => wb.open('models')}><Cpu size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.models}</span><kbd class="side-label">Ctrl+M</kbd></button>
    <button type="button" class="side-action" title={`${wb.text.settings} · Ctrl+,`} aria-label={wb.text.settings}
      onclick={() => wb.open('settings')}><SlidersHorizontal size={16} strokeWidth={1.5} /><span class="side-label flex-1">{wb.text.settings}</span><kbd class="side-label">Ctrl+,</kbd></button>
  </div>
</nav>

<style>
  nav { position: relative; display: flex; min-height: 0; flex-direction: column; border-right: 1px solid var(--line-soft); background: var(--bg-deep); }
  .new-job { flex: 1; justify-content: start; background: transparent; }
  .new-controls { display: flex; align-items: center; gap: 5px; padding: 12px; }
  .sidebar-heading { display: flex; justify-content: space-between; gap: 8px; padding: 12px 8px 4px; color: var(--fg-subtle); font-size: var(--text-xs); }
  .job { margin-block: 2px; min-height: 48px; }
  .tool-launch { display: flex; align-items: center; }
  .tool-launch .more[aria-expanded='true'] :global(svg) { transform: rotate(180deg); }
  .compact .tool-launch { flex-direction: column; }
  @media (max-width: 800px) { .tool-launch { flex-direction: column; } }
  .sidebar-foot { display: grid; flex: none; padding: 4px 6px; border-top: 1px solid var(--line-soft); }
  .sidebar-foot h2 { padding-top: 4px; }
  .sidebar-foot small { max-width: 75px; }
  .search-box { display: flex; position: relative; gap: 4px; padding: 4px; }
  kbd { border: 1px solid var(--line); border-radius: var(--radius-control); padding-inline: 4px; color: var(--fg-subtle); font: var(--text-2xs)/var(--leading-body) var(--font-en); }
  .compact .side-label, .compact .sidebar-heading { display: none; }
  .compact .new-controls { flex-direction: column; padding-inline: 4px; }
  .compact .new-job, .compact .side-action { justify-content: center; padding-inline: 0; }
  .compact .search-box { position: absolute; z-index: 2; top: 48px; left: 100%; width: 230px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  @media (max-width: 800px) {
    .side-label, .sidebar-heading { display: none; }
    .new-controls { flex-direction: column; padding-inline: 4px; }
    .new-job, .side-action { justify-content: center; padding-inline: 0; }
    .search-box { position: absolute; z-index: 2; top: 48px; left: 100%; width: 200px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  }
</style>
