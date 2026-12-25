<script lang="ts">
  import { Check, ChevronLeft, ChevronRight, CircleAlert, FolderDown, FolderOpen, Info, LoaderCircle, Map as MapIcon, RefreshCw, Search, X } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow, JobCard, LauncherFolder, PackRow } from './flow';
  import { flowCopy, fmt, jobLabel, packStateLabel, problemText } from './flowCopy';
  import { formatRelativeTime, packPrimaryCta } from './flowView';
  import type { LauncherId, Locale } from './ipc';
  import { launcherName, loaderLabel } from './launcherCopy';
  import PackAvatar from './PackAvatar.svelte';
  import RawError from './RawError.svelte';

  let {
    flow,
    locale,
    showV20Notice = false,
    onDismissV20,
  }: {
    flow: Flow;
    locale: Locale;
    showV20Notice?: boolean;
    onDismissV20?: () => void;
  } = $props();

  const knownLaunchers: LauncherId[] = ['curseforge', 'modrinth', 'prism', 'multimc'];

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let packsView = $derived(flow.packs);
  let num = $derived(new Intl.NumberFormat(locale));
  let query = $state('');
  let launcherFilter = $state<LauncherId | 'all'>('all');
  let mapMenuOpen = $state(false);
  let page = $state(0);
  const pageSize = 24;
  const now = Date.now();

  let activeLaunchers = $derived(packsView.launchers.filter((item) => item.packs > 0));
  let unreadableLaunchers = $derived(packsView.launchers.filter((item) => item.problem !== null));
  let checkedLaunchers = $derived.by((): LauncherFolder[] => {
    const byId = new Map(packsView.launchers.map((item) => [item.launcher, item]));
    return knownLaunchers.map((launcher) => byId.get(launcher) ?? { launcher, path: null, custom: false, packs: 0, problem: null });
  });

  // Hand-chosen packs (or maps/ZIPs) that have a job stay visible on Pick even without a launcher.
  let manualJobs = $derived.by((): JobCard[] => {
    const knownPaths = new Set(packsView.packs.map((pack) => pack.path));
    const pinnedIds = new Set(packsView.pinned.map((job) => job.id));
    const seenPaths = new Set<string>();
    const list: JobCard[] = [];
    for (const job of flow.past) {
      if (knownPaths.has(job.pack.path) || pinnedIds.has(job.id) || seenPaths.has(job.pack.path)) continue;
      seenPaths.add(job.pack.path);
      list.push(job);
    }
    return list;
  });

  type PickCard = { kind: 'job'; id: string; job: JobCard } | { kind: 'pack'; id: string; pack: PackRow };

  // Packs with a job come first (waiting/active before done), then untouched launcher packs.
  let allCards = $derived.by((): PickCard[] => {
    const jobCards: PickCard[] = manualJobs.map((job) => ({ kind: 'job', id: `job:${job.id}`, job }));
    const withJob: PickCard[] = [];
    const rest: PickCard[] = [];
    for (const pack of packsView.packs) {
      if (pack.job) withJob.push({ kind: 'pack', id: pack.id, pack });
      else rest.push({ kind: 'pack', id: pack.id, pack });
    }
    const rank = (card: PickCard): number => {
      const job = card.kind === 'job' ? card.job : card.pack.job;
      if (!job) return 3;
      if (job.need || job.waits || job.hold) return 0;
      if (job.status !== 'done') return 1;
      return 2;
    };
    const stamp = (card: PickCard): number =>
      card.kind === 'job' ? card.job.changedAt : (card.pack.job?.changedAt ?? card.pack.playedAt ?? 0);
    const prioritized = [...jobCards, ...withJob].toSorted((a, b) => rank(a) - rank(b) || stamp(b) - stamp(a));
    return [...prioritized, ...rest];
  });

  let filtered = $derived.by((): PickCard[] => {
    const needle = query.trim().toLocaleLowerCase();
    return allCards.filter((item) => {
      if (item.kind === 'job') {
        if (launcherFilter !== 'all' && item.job.pack.launcher !== launcherFilter) return false;
        if (!needle) return true;
        return item.job.pack.name.toLocaleLowerCase().includes(needle)
          || (item.job.pack.version ?? '').toLocaleLowerCase().includes(needle);
      }
      const { pack } = item;
      if (launcherFilter !== 'all' && pack.launcher !== launcherFilter) return false;
      if (!needle) return true;
      return pack.name.toLocaleLowerCase().includes(needle)
        || (pack.version ?? '').toLocaleLowerCase().includes(needle)
        || launcherName(pack.launcher).toLocaleLowerCase().includes(needle);
    });
  });

  let totalPages = $derived(Math.max(1, Math.ceil(filtered.length / pageSize)));
  let safePage = $derived(Math.min(page, totalPages - 1));
  let visible = $derived(filtered.slice(safePage * pageSize, (safePage + 1) * pageSize));
  let hasPinnedActive = $derived(packsView.pinned.some((job) => job.status !== 'done'));
  let isEmpty = $derived(!packsView.loading && allCards.length === 0 && packsView.pinned.length === 0);

  function packMeta(pack: PackRow): string[] {
    const parts: string[] = [];
    if (pack.version) parts.push(pack.version);
    const loader = loaderLabel(pack.loader, pack.minecraft);
    if (loader) parts.push(loader);
    if (pack.minecraft) parts.push(`MC ${pack.minecraft}`);
    parts.push(launcherName(pack.launcher));
    if (pack.playedAt) parts.push(formatRelativeTime(pack.playedAt, now, t));
    return parts;
  }

  function jobMeta(job: JobCard): string[] {
    const parts: string[] = [];
    const p = job.pack;
    if (p.version) parts.push(p.version);
    const loader = loaderLabel(p.loader, p.minecraft);
    if (loader) parts.push(loader);
    if (p.minecraft) parts.push(`MC ${p.minecraft}`);
    if (p.launcher) parts.push(launcherName(p.launcher));
    else if (p.map) parts.push(job.way ? (job.way === 'pack' ? t.wayPackTitle : t.wayCopyTitle) : (t.mapOrZip.split('·')[0]?.trim() || 'Map'));
    else if (p.zip) parts.push('ZIP');
    parts.push(formatRelativeTime(job.changedAt, now, t));
    return parts;
  }

  function jobTone(job: JobCard): string {
    if (job.need || job.waits || job.hold) return 'pill-warn';
    if (job.status === 'done') return job.applied ? 'pill-info' : 'pill-sage';
    if (job.status === 'running' || job.status === 'finishing') return 'pill-cream';
    return '';
  }

  function jobPill(job: JobCard): string {
    if (job.status === 'done' && !job.hold && job.applied) return t.stateApplied;
    return jobLabel(job, t);
  }

  function stateTone(pack: PackRow): string {
    if (pack.state === 'open') return pack.job?.need || pack.job?.waits ? 'pill-warn' : 'pill-cream';
    if (pack.job?.hold) return 'pill-warn';
    if (pack.state === 'shared') return 'pill-sage';
    if (pack.state === 'updated') return 'pill-warn';
    if (pack.state === 'translated') return pack.applied ? 'pill-info' : 'pill-cream';
    return '';
  }
</script>

<main class={['stage-wrap', { 'is-centered': isEmpty && packsView.pinned.length === 0 }]}>
  {#if isEmpty}
    <!-- Empty state: full open two-column stage with question title, direct pickers, drop target, and checked launchers -->
    <div class="empty-wrap stage-enter">
      {#if showV20Notice}
        {@render v20Banner()}
      {/if}
      {#if packsView.pinned.length > 0}
        {@render pinnedSection()}
      {/if}
      {#if packsView.problem}
        {@render packProblem()}
      {/if}

      <div class="split-stage is-middle">
        <section class="split-left">
          <div class="head-stack">
            <h1 class="hero-title">{t.pickTitle}</h1>
            <p class="fact-line">{t.emptyPacksTitle} · {t.emptyPacksSub}</p>
          </div>

          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-primary" disabled={packsView.opening !== null} onclick={() => void flow.pickFolder()}>
              <FolderOpen size={17} aria-hidden="true" />{t.choosePackFolder}
            </button>
            {@render mapMenu()}
            <button type="button" class="btn btn-ghost" onclick={() => void flow.findPacks()}>
              <RefreshCw size={15} aria-hidden="true" />{t.findAgain}
            </button>
          </div>

          {#if flow.takesDrops}
            <div class="drop-zone">
              <FolderDown size={18} aria-hidden="true" />
              <span>{t.dropAnywhere}</span>
            </div>
          {/if}
        </section>

        <section class="split-right" aria-label={t.checkedLaunchers}>
          <div class="launcher-plate plate">
            <div class="launcher-plate-head">
              <span class="eyebrow-xs">{t.checkedLaunchers}</span>
            </div>
            <div class="launcher-rows">
              {#each checkedLaunchers as folder (folder.launcher)}
                <div class="launcher-check-row">
                  <div class="launcher-check-info">
                    <div class="launcher-check-title">
                      <strong>{launcherName(folder.launcher)}</strong>
                      {#if folder.problem}
                        <span class="pill pill-warn">{problemText(folder.problem.code, t)}</span>
                      {:else if folder.path}
                        <span class="pill">{t.launcherEmpty}</span>
                      {:else}
                        <span class="pill">{t.launcherNotFound}</span>
                      {/if}
                    </div>
                    {#if folder.path}
                      <span class="fact-line mono truncate" title={folder.path}>{folder.path}</span>
                    {/if}
                    {#if folder.problem?.detail}
                      <RawError detail={folder.problem.detail} label={t.rawDetails} />
                    {/if}
                  </div>
                  <div class="launcher-check-actions">
                    <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.setLauncherFolder(folder.launcher, false)}>
                      {t.pickFolderAgain}
                    </button>
                    {#if folder.custom}
                      <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.setLauncherFolder(folder.launcher, true)}>
                        {t.resetFolder}
                      </button>
                    {/if}
                  </div>
                </div>
              {/each}
            </div>
          </div>
        </section>
      </div>
    </div>
  {:else}
    <div class="library-stage stage-enter">
      <header class="library-head">
        <div class="library-head-left">
          <div class="title-row">
            <h1 class="hero-title-sm">{t.pickTitle}</h1>
            {#if !packsView.loading && allCards.length > 0}
              <span class="pill">{fmt(t.packCount, { n: num.format(allCards.length) })}</span>
            {/if}
          </div>
        </div>

        <div class="library-head-actions">
          {@render mapMenu()}
          <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.pickFolder()}>
            <FolderOpen size={16} aria-hidden="true" />{packsView.packs.length === 0 ? t.choosePackFolder : t.otherFolder}
          </button>
        </div>
      </header>

      {#if showV20Notice}
        {@render v20Banner()}
      {/if}

      {#if packsView.pinned.length > 0}
        {@render pinnedSection()}
      {/if}

      {#if packsView.problem}
        {@render packProblem()}
      {/if}

      {#each unreadableLaunchers as folder (folder.launcher)}
        <div class="notice-box is-warn" role="alert">
          <CircleAlert size={20} class="warning-text" aria-hidden="true" />
          <div class="notice-box-body">
            <strong class="notice-box-title">{fmt(t.unreadableLauncher, { launcher: launcherName(folder.launcher) })}</strong>
            {#if folder.problem}
              <p class="notice-box-sub">{problemText(folder.problem.code, t)}</p>
              <RawError detail={folder.problem.detail} label={t.rawDetails} />
            {/if}
            <div class="action-bar">
              <button type="button" class="btn btn-sm btn-secondary" onclick={() => void flow.setLauncherFolder(folder.launcher, false)}>
                {t.pickFolderAgain}
              </button>
              {#if folder.custom}
                <button type="button" class="btn btn-sm btn-ghost" onclick={() => void flow.setLauncherFolder(folder.launcher, true)}>
                  {t.resetFolder}
                </button>
              {/if}
            </div>
          </div>
        </div>
      {/each}

      {#if packsView.loading}
        <div class="plate plate-pad state-plate" role="status">
          <LoaderCircle size={22} class="spin" aria-hidden="true" />
          <span>{t.loadingPacks}</span>
        </div>
      {:else}
        {#if allCards.length > 5 || activeLaunchers.length > 1}
          <div class="search-bar">
            <div class="input-wrap">
              <Search size={17} aria-hidden="true" />
              <input
                type="search"
                class="text-input"
                bind:value={query}
                oninput={() => (page = 0)}
                placeholder={t.searchPacks}
                aria-label={t.searchPacks}
              />
            </div>
            {#if activeLaunchers.length > 1}
              <div class="chip-row" role="group" aria-label={t.myModpacks}>
                <button type="button" class={['chip-btn', { 'is-active': launcherFilter === 'all' }]}
                  onclick={() => { launcherFilter = 'all'; page = 0; }}>
                  {t.allLaunchers} <span class="chip-count">{num.format(allCards.length)}</span>
                </button>
                {#each activeLaunchers as item (item.launcher)}
                  <button type="button" class={['chip-btn', { 'is-active': launcherFilter === item.launcher }]}
                    onclick={() => { launcherFilter = item.launcher; page = 0; }}>
                    {launcherName(item.launcher)} <span class="chip-count">{num.format(item.packs)}</span>
                  </button>
                {/each}
              </div>
            {/if}
          </div>
        {/if}

        {#if visible.length === 0 && packsView.pinned.length === 0}
          <div class="plate plate-pad state-plate">
            <span>{t.emptyPacksTitle}</span>
          </div>
        {:else if visible.length > 0}
          <div class="plate-list" role="list">
            {#each visible as item, idx (item.id)}
              {@const isPrimaryRow = !hasPinnedActive && safePage === 0 && idx === 0}
              {#if item.kind === 'job'}
                {@const job = item.job}
                <div class="pack-row" role="listitem">
                  <PackAvatar name={job.pack.name} icon={job.pack.icon} map={job.pack.map} />
                  <div class="pack-row-info">
                    <div class="pack-row-name name-original" title={job.pack.name}>{job.pack.name}</div>
                    <div class="pack-row-meta">
                      {#each jobMeta(job) as part, mIdx (part + mIdx)}
                        {#if mIdx > 0}<span class="fact-dot" aria-hidden="true"></span>{/if}
                        <span>{part}</span>
                      {/each}
                      {#if job.left > 0}
                        <span class="fact-dot" aria-hidden="true"></span>
                        <span class="warning-text">{t.statLeft} {num.format(job.left)}</span>
                      {/if}
                    </div>
                  </div>
                  <div class="pack-row-state">
                    <span class={['pill', jobTone(job)]}>
                      {#if job.status === 'done' && !job.hold}<Check size={12} aria-hidden="true" />{/if}
                      {jobPill(job)}
                    </span>
                  </div>
                  <div class="pack-row-action">
                    <button
                      type="button"
                      class={['btn btn-sm', isPrimaryRow ? 'btn-primary' : 'btn-secondary']}
                      onclick={() => flow.openJob(job.id)}
                    >
                      {job.status === 'done' ? t.viewFinished : t.viewRunning}
                    </button>
                  </div>
                </div>
              {:else}
                {@const pack = item.pack}
                {@const opening = packsView.opening === pack.id}
                <div class="pack-row" role="listitem">
                  <PackAvatar name={pack.name} icon={pack.icon} map={pack.map} />
                  <div class="pack-row-info">
                    <div class="pack-row-name name-original" title={pack.name}>{pack.name}</div>
                    <div class="pack-row-meta">
                      {#each packMeta(pack) as part, mIdx (part + mIdx)}
                        {#if mIdx > 0}<span class="fact-dot" aria-hidden="true"></span>{/if}
                        <span>{part}</span>
                      {/each}
                    </div>
                  </div>
                  <div class="pack-row-state">
                    <span class={['pill', stateTone(pack)]}>
                      {packStateLabel(pack, t)}
                    </span>
                  </div>
                  <div class="pack-row-action">
                    <button
                      type="button"
                      class={['btn btn-sm', isPrimaryRow ? 'btn-primary' : pack.state === 'shared' ? 'btn-sage-soft' : 'btn-secondary']}
                      disabled={packsView.opening !== null}
                      onclick={() => ((pack.state === 'open' || pack.job?.hold) && pack.job ? flow.openJob(pack.job.id) : void flow.pickPack(pack.id))}
                    >
                      {opening ? t.openingPack : packPrimaryCta(pack, t)}
                    </button>
                  </div>
                </div>
              {/if}
            {/each}
          </div>

          {#if totalPages > 1}
            <nav class="pager" aria-label={t.myModpacks}>
              <span class="fact-line">
                {fmt(t.pageInfo, {
                  from: num.format(safePage * pageSize + 1),
                  to: num.format(Math.min(filtered.length, (safePage + 1) * pageSize)),
                  total: num.format(filtered.length),
                })}
              </span>
              <div class="action-bar">
                <button type="button" class="btn btn-sm btn-secondary" aria-label={base.previous} disabled={safePage === 0} onclick={() => (page = safePage - 1)}>
                  <ChevronLeft size={16} aria-hidden="true" />
                </button>
                <span class="fact-line">{num.format(safePage + 1)} / {num.format(totalPages)}</span>
                <button type="button" class="btn btn-sm btn-secondary" aria-label={base.next} disabled={safePage >= totalPages - 1} onclick={() => (page = safePage + 1)}>
                  <ChevronRight size={16} aria-hidden="true" />
                </button>
              </div>
            </nav>
          {/if}
        {/if}

        {#if flow.takesDrops}
          <div class="drop-strip">
            <FolderDown size={15} aria-hidden="true" />
            <span>{t.dropAnywhere}</span>
          </div>
        {/if}
      {/if}
    </div>
  {/if}
</main>

{#snippet mapMenu()}
  <div class="map-menu-wrap">
    <button type="button" class="btn btn-sm btn-secondary" aria-expanded={mapMenuOpen} onclick={() => (mapMenuOpen = !mapMenuOpen)}>
      <MapIcon size={16} aria-hidden="true" />{t.mapOrZip}
    </button>
    {#if mapMenuOpen}
      <div class="map-popover" role="dialog" aria-label={t.mapPickerTitle}>
        <button type="button" class="map-option" onclick={() => { mapMenuOpen = false; void flow.pickMap(false); }}>
          <strong>{t.mapOrZip.split('·')[0]?.trim() || t.mapOrZip}</strong>
          <span>{t.mapFolderDesc}</span>
        </button>
        <button type="button" class="map-option" onclick={() => { mapMenuOpen = false; void flow.pickMap(true); }}>
          <strong>ZIP</strong>
          <span>{t.mapZipDesc}</span>
        </button>
      </div>
    {/if}
  </div>
{/snippet}

{#snippet v20Banner()}
  <section class="notice-box is-info" aria-label={t.v20BannerTitle}>
    <Info size={20} class="info-ic" aria-hidden="true" />
    <div class="notice-box-body">
      <strong class="notice-box-title">{t.v20BannerTitle}</strong>
      <p class="notice-box-sub">{t.v20BannerSub}</p>
    </div>
    {#if onDismissV20}
      <button type="button" class="icon-control quiet" aria-label={t.dismiss} onclick={onDismissV20}><X size={16} /></button>
    {/if}
  </section>
{/snippet}

{#snippet pinnedSection()}
  <div class="pinned-stack">
    {#each packsView.pinned as job, idx (job.id)}
      {@const isWarn = job.status === 'waiting' || job.status === 'needs'}
      {@const isDone = job.status === 'done'}
      {@const pct = job.progress != null ? Math.round(job.progress * 100) : null}
      <section class={['pinned-banner', { 'is-warn': isWarn, 'is-done': isDone }]}>
        <div class="pinned-left">
          <PackAvatar name={job.pack.name} icon={job.pack.icon} map={job.pack.map} />
          <div class="pinned-info">
            <div class="pinned-title">
              <span class="name-original truncate" title={job.pack.name}>{job.pack.name}</span>
              <span class={['pill', isWarn ? 'pill-warn' : isDone ? 'pill-sage' : 'pill-cream']}>
                {#if isDone}<Check size={12} aria-hidden="true" />{/if}
                {isDone && job.unseen ? t.finishedInBg : jobLabel(job, t)}
              </span>
            </div>
            {#if !isDone && pct !== null}
              <div class="pinned-bar-wrap">
                <div class="pinned-bar"><div class="pinned-bar-fill" style:width={`${pct}%`}></div></div>
                <span class="fact-line">
                  <span>{pct}%</span>
                  {#if job.lines}
                    <span class="fact-dot" aria-hidden="true"></span>
                    <span>{num.format(job.lines.done)} / {num.format(job.lines.total)}</span>
                  {/if}
                </span>
              </div>
            {/if}
          </div>
        </div>
        <button type="button" class={['btn btn-sm', idx === 0 && !isDone ? 'btn-primary' : 'btn-secondary']} onclick={() => flow.openJob(job.id)}>
          {isDone ? t.viewFinished : t.viewRunning}
        </button>
      </section>
    {/each}
  </div>
{/snippet}

{#snippet packProblem()}
  {#if packsView.problem}
    <div class="notice-box is-danger" role="alert">
      <CircleAlert size={20} class="danger-text" aria-hidden="true" />
      <div class="notice-box-body">
        <strong class="notice-box-title">{problemText(packsView.problem.code, t)}</strong>
        <RawError detail={packsView.problem.detail} label={t.rawDetails} />
      </div>
    </div>
  {/if}
{/snippet}

<style>
  .empty-wrap { display: flex; flex-direction: column; gap: 20px; width: 100%; }
  .head-stack { display: flex; flex-direction: column; gap: 8px; }
  .drop-zone {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 16px 18px;
    border: 1px dashed var(--line-strong);
    border-radius: var(--radius-stage);
    background: var(--surface);
    color: var(--fg-2);
    font-size: var(--fs-sm);
  }
  .drop-zone :global(svg) { color: var(--cream); flex: none; }
  .drop-strip {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    padding: 12px 16px;
    border: 1px dashed var(--line);
    border-radius: var(--radius-stage);
    color: var(--fg-muted);
    font-size: var(--fs-xs);
  }

  .launcher-plate { overflow: hidden; }
  .launcher-plate-head { padding: 10px 16px; background: var(--bg-deep); border-bottom: 1px solid var(--line-soft); }
  .eyebrow-xs { font-size: var(--fs-xs); font-weight: 650; color: var(--fg-muted); }
  .launcher-rows { display: flex; flex-direction: column; }
  .launcher-check-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px 14px;
    padding: 12px 16px;
    border-top: 1px solid var(--line-soft);
  }
  .launcher-check-row:first-child { border-top: none; }
  .launcher-check-info { display: flex; flex-direction: column; gap: 3px; min-width: 0; flex: 1 1 180px; }
  .launcher-check-title { display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
  .launcher-check-title strong { font-size: var(--fs-sm); color: var(--fg); }
  .launcher-check-actions { display: flex; align-items: center; gap: 6px; flex: none; }

  .library-head { display: flex; flex-wrap: wrap; align-items: flex-end; justify-content: space-between; gap: 16px; }
  .library-head-left { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .title-row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  .library-head-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .map-menu-wrap { position: relative; }
  .map-popover {
    position: absolute;
    inset: calc(100% + 6px) auto auto 0;
    z-index: 15;
    width: 240px;
    padding: 6px;
    border-radius: var(--radius-pop);
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: var(--shadow-pop);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .library-head-actions .map-popover { inset: calc(100% + 6px) 0 auto auto; }
  .map-option {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 10px 12px;
    border-radius: var(--radius-control);
    min-height: 44px;
  }
  .map-option:hover { background: var(--surface-2); }
  .map-option strong { font-size: var(--fs-sm); color: var(--fg); }
  .map-option span { font-size: var(--fs-xs); color: var(--fg-muted); }

  .pinned-stack { display: flex; flex-direction: column; gap: 10px; }
  .pinned-banner {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 14px 20px;
    padding: 14px 18px;
    border-radius: var(--radius-stage);
    background: var(--sage-soft);
    border: 1px solid color-mix(in srgb, var(--sage) 40%, var(--line));
  }
  .pinned-banner.is-warn { background: var(--warn-soft); border-color: color-mix(in srgb, var(--warn) 40%, var(--line)); }
  .pinned-banner.is-done { background: var(--surface); border-color: var(--sage); }
  .pinned-left { display: flex; align-items: center; gap: 14px; min-width: 0; flex: 1 1 320px; }
  .pinned-info { display: flex; flex-direction: column; gap: 4px; min-width: 0; flex: 1; }
  .pinned-title { font-size: var(--fs-base); font-weight: 650; color: var(--fg); display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
  .pinned-bar-wrap { display: flex; align-items: center; gap: 10px; margin-top: 2px; }
  .pinned-bar { flex: 1; max-width: 240px; height: 5px; border-radius: var(--radius-full); background: color-mix(in srgb, var(--fg) 14%, transparent); overflow: hidden; }
  .pinned-bar-fill { height: 100%; background: var(--sage); border-radius: var(--radius-full); }

  .search-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; }
  .input-wrap { position: relative; display: flex; align-items: center; flex: 1 1 260px; min-width: 0; }
  .input-wrap :global(svg) { position: absolute; inset-inline-start: 14px; color: var(--fg-subtle); pointer-events: none; }
  .input-wrap .text-input { padding-inline-start: 40px; }
  .chip-count { font-size: var(--fs-xs); color: var(--fg-muted); }
  .chip-btn.is-active .chip-count { color: var(--cream); }

  .pack-row {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto auto;
    align-items: center;
    gap: 14px 18px;
    padding: 14px 18px;
    min-height: 76px;
    transition: background-color var(--dur-fast) ease;
  }
  .pack-row:hover { background: var(--surface-2); }
  .pack-row-info { display: flex; flex-direction: column; gap: 4px; min-width: 0; }
  .pack-row-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pack-row-meta { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; font-size: var(--fs-xs); color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .pack-row-state, .pack-row-action { display: flex; align-items: center; justify-content: flex-end; }
  .pack-row-action .btn { min-width: 128px; }

  .state-plate { display: flex; align-items: center; gap: 12px; color: var(--fg-2); }
  .pager { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; }
  .notice-box :global(.info-ic) { color: var(--info); flex: none; margin-top: 2px; }

  @media (max-width: 720px) {
    .pack-row { grid-template-columns: auto minmax(0, 1fr); gap: 10px 14px; }
    .pack-row-state { grid-column: 1 / -1; justify-content: flex-start; }
    .pack-row-action { grid-column: 1 / -1; justify-content: stretch; }
    .pack-row-action .btn { width: 100%; }
  }
  :global([data-text-scale='200']) .pack-row { grid-template-columns: auto minmax(0, 1fr); }
  :global([data-text-scale='200']) .pack-row-state,
  :global([data-text-scale='200']) .pack-row-action { grid-column: 1 / -1; justify-content: flex-start; }
</style>
