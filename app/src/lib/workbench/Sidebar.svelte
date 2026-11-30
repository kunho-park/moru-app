<script lang="ts">
  import { ChevronDown, Cpu, Image, ListChecks, Map, Plus, Search, SlidersHorizontal, Trash, User, Wrench, X } from '@lucide/svelte';
  import { tick } from 'svelte';
  import { MediaQuery, SvelteSet } from 'svelte/reactivity';
  import { shownPath, type Job } from './ipc';
  import PackMark from './PackMark.svelte';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let finding = $state(false);
  let extraTools = $state(false);
  let search = $state('');
  let field = $state<HTMLInputElement>();
  let nav = $state<HTMLElement>();
  let selectToggle = $state<HTMLButtonElement>();
  let visible = $derived(wb.jobs.filter((job) => `${jobName(job)} ${job.source} ${job.target} ${job.model}`
    .toLocaleLowerCase().includes(search.trim().toLocaleLowerCase())));
  let current = $derived(visible.filter((job) => job.state === 'running' || job.state === 'paused'));
  let past = $derived(visible.filter((job) => job.state === 'completed' || job.state === 'cancelled'));
  // The review pane and windows up to 800 px show the sidebar as icons only.
  const narrow = new MediaQuery('max-width: 800px');
  let compact = $derived(wb.pane === 'review' && wb.dialog?.kind !== 'models' && wb.dialog?.kind !== 'settings');
  let rail = $derived(compact || narrow.current);
  let selecting = $state(false);
  const selected = new SvelteSet<string>();
  let choosing = $derived(selecting && wb.jobs.length > 0);
  // The icon rail opens as a drawer over the conversation to choose jobs.
  let drawer = $derived(choosing && rail);
  let picked = $derived(wb.jobs.filter((job) => selected.has(job.id) && wb.jobDeletable(job)));

  async function toggleSearch() {
    finding = !finding;
    if (finding) { await tick(); field?.focus(); }
    else search = '';
  }

  function choose(jobs: Job[], on: boolean) {
    for (const job of jobs) {
      if (on) selected.add(job.id);
      else selected.delete(job.id);
    }
  }

  async function leave() {
    const inside = Boolean(nav?.contains(document.activeElement));
    selecting = false;
    selected.clear();
    if (inside) { await tick(); selectToggle?.focus(); }
  }

  async function startChoosing() {
    selecting = true;
    if (!rail) return;
    await tick();
    nav?.querySelector<HTMLInputElement>('input[type="checkbox"]:not(:disabled)')?.focus();
  }

  async function remove() {
    const answered = await wb.deleteJobs(picked.map((job) => job.id));
    for (const id of [...selected]) if (!wb.jobs.some((job) => job.id === id)) selected.delete(id);
    // The wide list keeps jobs the app kept chosen for another try; the drawer
    // closes once the app answered.
    if (!selected.size || (drawer && answered)) await leave();
  }

  function outside(event: PointerEvent) {
    if (!drawer || wb.deleting || !(event.target instanceof Element) || nav?.contains(event.target) ||
      event.target.closest('dialog')) return;
    void leave();
  }

  function escape(event: KeyboardEvent) {
    if (!choosing || event.key !== 'Escape' || event.defaultPrevented || event.isComposing ||
      document.querySelector('dialog[open]')) return;
    // Escape elsewhere belongs to what has focus there.
    const active = document.activeElement;
    if (active && active !== document.body && !nav?.contains(active)) return;
    event.preventDefault();
    void leave();
  }
</script>

<svelte:window onkeydown={escape} onpointerdown={outside} />

{#snippet face(job: Job)}
  {#if job.instance?.icon}<img class="job-icon" src={job.instance.icon} alt="" />{:else}<PackMark name={jobName(job)} />{/if}
  <span class="side-label min-w-0">
    <strong class="name-original block truncate text-fg">{jobName(job)}</strong>
    <!-- While choosing, an applied job says why it cannot be chosen. -->
    <small class="block truncate subtle">{job.instance?.version ? `${job.instance.version} · ` : ''}{choosing && job.applied ? wb.text.appliedStatus : wb.text[wb.jobStatus(job)]}</small>
  </span>
{/snippet}

{#snippet jobRows(jobs: Job[], label: string)}
  {#if jobs.length}
    {@const open = jobs.filter((job) => wb.jobDeletable(job))}
    {@const chosen = open.filter((job) => selected.has(job.id)).length}
    <h2 class="sidebar-heading">
      {#if choosing}
        <label class="group-pick">
          <input type="checkbox" checked={chosen > 0 && chosen === open.length} indeterminate={chosen > 0 && chosen < open.length}
            disabled={!open.length} aria-label={`${label} · ${wb.text.selectAll}`}
            onchange={(event) => choose(open, event.currentTarget.checked)} /><span>{label}</span>
        </label>
      {:else}
        <span>{label}</span>
      {/if}
      <span class="tabular">{wb.number(jobs.length)}</span>
    </h2>
    <ul>
      {#each jobs as job (job.id)}
        <li>
          {#if choosing}
            {@const locked = !wb.jobDeletable(job)}
            <label class={['side-action job pick', { locked }]} title={shownPath(job.modpack)}>
              <input type="checkbox" checked={!locked && selected.has(job.id)} disabled={locked}
                onchange={(event) => choose([job], event.currentTarget.checked)} />
              {@render face(job)}
            </label>
          {:else}
            <button type="button" class="side-action job" aria-current={wb.jobId === job.id ? 'true' : undefined}
              aria-label={`${jobName(job)} · ${wb.text[wb.jobStatus(job)]}`} title={shownPath(job.modpack)} onclick={() => { wb.close(); wb.showJob(job.id); }}>
              {@render face(job)}
            </button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
{/snippet}

{#if drawer}<div class="scrim" aria-hidden="true"></div>{/if}
<nav bind:this={nav} class={{ compact: compact && !drawer, drawer }} aria-label={wb.text.workbench}>
  <div class="new-controls">
    <button class="control new-job" type="button" title={wb.text.newJob} aria-label={wb.text.newJob} onclick={() => { wb.close(); wb.newJob(); }}>
      <Plus size={15} strokeWidth={1.5} /><span class="side-label">{wb.text.newJob}</span>
    </button>
    {#if wb.jobs.length}
      <button type="button" class="icon-control quiet" title={wb.text.searchJobs} aria-label={wb.text.searchJobs}
        aria-expanded={finding} onclick={toggleSearch}><Search size={16} strokeWidth={1.5} /></button>
      <button type="button" class="icon-control quiet" bind:this={selectToggle} title={wb.text.selectJobs} aria-label={wb.text.selectJobs}
        aria-pressed={choosing} onclick={() => (choosing ? leave() : startChoosing())}><ListChecks size={16} strokeWidth={1.5} /></button>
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
  {#if choosing}
    <div class="select-bar" role="group" aria-label={wb.text.selectJobs}>
      <span class="tabular" aria-live="polite">{wb.text.selectedJobs.replace('{n}', wb.number(picked.length))}</span>
      <div class="select-actions">
        <button type="button" class="control danger-text" disabled={!picked.length || wb.deleting} onclick={remove}>
          <Trash size={14} strokeWidth={1.5} />{wb.text.deleteSelected}
        </button>
        <button type="button" class="control quiet" onclick={leave}>{wb.text.cancel}</button>
      </div>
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
  .new-job .side-label { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .new-controls { display: flex; align-items: center; gap: 5px; padding: 12px; }
  @media (max-width: 1050px) { .new-controls { gap: 4px; padding-inline: 8px; } }
  .new-controls [aria-pressed='true'] { background: var(--surface-2); color: var(--fg); }
  .sidebar-heading { display: flex; justify-content: space-between; gap: 8px; padding: 12px 8px 4px; color: var(--fg-subtle); font-size: var(--text-xs); }
  .group-pick { display: flex; align-items: center; gap: 8px; min-width: 0; cursor: pointer; }
  .job-icon { width: 34px; height: 34px; object-fit: cover; border-radius: var(--radius-control); }
  .job { margin-block: 2px; min-height: 48px; }
  .pick { cursor: pointer; }
  .pick.locked { opacity: 0.65; cursor: default; }
  input[type='checkbox'] { flex: none; margin: 0; }
  input[type='checkbox']:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .select-bar { display: flex; flex: none; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 6px 8px; padding: 8px 10px; border-top: 1px solid var(--line-soft); color: var(--fg-2); font-size: var(--text-xs); }
  .select-actions { display: flex; gap: 4px; margin-inline-start: auto; }
  .tool-launch { display: flex; align-items: center; }
  .tool-launch .more[aria-expanded='true'] :global(svg) { transform: rotate(180deg); }
  .compact .tool-launch { flex-direction: column; }
  @media (max-width: 800px) { .tool-launch { flex-direction: column; } }
  .sidebar-foot { display: grid; flex: none; padding: 4px 6px; border-top: 1px solid var(--line-soft); }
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
  /* Choosing jobs from the icon rail: the full list floats over the conversation. */
  .scrim { position: absolute; z-index: 5; inset: 0; background: color-mix(in srgb, var(--bg-deep) 68%, transparent); }
  .drawer { position: absolute; z-index: 6; inset-block: 0; inset-inline-start: 0; width: min(var(--app-sidebar), calc(100% - 64px)); box-shadow: var(--shadow-pop); }
  .drawer .side-label { display: inline; }
  .drawer .sidebar-heading { display: flex; }
  .drawer .new-controls { flex-direction: row; padding-inline: 12px; }
  .drawer .new-job, .drawer .side-action { justify-content: start; padding-inline: 8px; }
  .drawer .tool-launch { flex-direction: row; }
  .drawer .search-box { position: relative; z-index: auto; top: auto; left: auto; width: auto; border: 0; background: none; }
</style>
