<script lang="ts">
  import { Check, FolderOpen, RefreshCw } from '@lucide/svelte';
  import { onMount } from 'svelte';
  import { shownPath, type LauncherId, type LauncherList } from './ipc';
  import { isLauncherId, launcherName, launcherText, packFacts } from './launcherCopy';
  import PackMark from './PackMark.svelte';
  import { instanceFolder } from './packIntent';
  import type { WorkbenchState } from './state.svelte';

  let { wb, onSelect, query = '', compact = false }: {
    wb: WorkbenchState;
    onSelect?: () => void | Promise<void>;
    query?: string;
    compact?: boolean;
  } = $props();
  const heading = $props.id();
  let text = $derived(launcherText(wb.locale));
  let search = $derived(query);
  let picking = $state(false);
  let busy = $derived(picking || wb.launcherBusy || wb.attaching || wb.scanning);
  let collator = $derived(new Intl.Collator(wb.locale, { numeric: true, sensitivity: 'base' }));
  let groups = $derived.by(() => {
    const byLauncher: Partial<Record<LauncherId, LauncherList['instances']>> = {};
    for (const instance of wb.launchers?.instances ?? []) (byLauncher[instance.launcher] ??= []).push(instance);
    return Object.entries(byLauncher).map(([launcher, packs]) => ({
      launcher,
      name: launcherName(launcher),
      packs: packs.sort((a, b) => collator.compare(a.name, b.name) || collator.compare(a.path, b.path)),
    })).sort((a, b) => collator.compare(a.name, b.name));
  });
  let results = $derived.by(() => {
    const value = normalize(search).trim();
    if (!value) return groups;
    const terms = value.split(/\s+/u);
    return groups.flatMap((group) => {
      const packs = group.packs.filter(({ name, path }) => {
        const label = normalize(`${name} ${instanceFolder(path)} ${group.name}`);
        return terms.every((term) => label.includes(term));
      });
      return packs.length ? [{ ...group, packs }] : [];
    });
  });
  let count = $derived(results.reduce((sum, group) => sum + group.packs.length, 0));
  let status = $derived(
    picking ? text.attaching
      : wb.launcherBusy || (!wb.launchers && !wb.launcherError) ? text.finding
      : count || wb.launcherError ? ''
      : groups.length ? wb.text.noMatches : text.empty,
  );
  // The backend's fixed message for an instance that left the list after it was read.
  let stale = $derived(wb.launcherError?.startsWith('The launcher instance is no longer available') ?? false);

  onMount(() => {
    if (!wb.launchers && !wb.launcherBusy) void wb.loadLaunchers();
  });

  function normalize(value: string): string {
    return value.normalize('NFKC').toLocaleLowerCase(wb.locale);
  }

  function refresh() {
    if (!busy) void wb.loadLaunchers();
  }

  function setRoot(launcher: LauncherId, reset: boolean) {
    if (!busy) void wb.setLauncherRoot(launcher, reset);
  }

  async function pick(id?: string) {
    if (busy) return;
    picking = true;
    try {
      const attached = id === undefined ? await wb.attach() : await wb.attachLauncher(id);
      if (attached) await onSelect?.();
    } finally {
      picking = false;
    }
  }
</script>

<section class={['launcher-picker', { compact }]} aria-labelledby={heading}>
  <div class="picker-head">
    <p id={heading} class="picker-title">
      {text.installed}
      {#if wb.launchers}<span class="badge" aria-hidden="true">{wb.number(count)}</span>{/if}
    </p>
    <button type="button" class="control quiet" aria-disabled={busy} onclick={refresh}>
      <RefreshCw size={14} strokeWidth={1.5} aria-hidden="true" />{wb.launcherError ? text.retry : text.refresh}
    </button>
  </div>

  {#if groups.length || query.trim()}
    <input type="search" class="field" aria-label={text.search} placeholder={text.search} bind:value={search} />
  {/if}

  <p class={status ? 'picker-status' : 'sr-only'} role="status">
    {status || (count && !wb.launcherError ? `${text.installed}: ${wb.number(count)}` : '')}
  </p>
  {#if wb.launcherError}
    <div class="picker-error">
      <p class="danger-text" role="alert">{stale ? text.stale : text.failed}</p>
      <details class="detail-text">
        <summary>{wb.text.raw}</summary>
        <pre class="raw-error mono">{wb.launcherError}</pre>
      </details>
    </div>
  {/if}

  {#if results.length}
    <div class="pack-list" aria-busy={wb.launcherBusy}>
      {#each results as group, g (group.launcher)}
        {@const launcherLabel = `${heading}-${g}`}
        <p class="group-name" id={launcherLabel}>{group.name}</p>
        <ul class="group-packs" aria-labelledby={launcherLabel}>
          {#each group.packs as pack, i (pack.id)}
            {@const packLabel = `${launcherLabel}-${i}`}
            {@const facts = packFacts(pack)}
            {@const current = pack.path === wb.folder}
            <li>
              <button type="button" class="pack-row" aria-disabled={busy} aria-current={current || undefined} onclick={() => pick(pack.id)}
                aria-labelledby={`${packLabel}-name ${launcherLabel}`} aria-describedby={`${facts ? `${packLabel}-facts ` : ''}${packLabel}-path`}>
                {#if pack.icon}<img class="pack-icon" src={pack.icon} alt="" />{:else}<PackMark name={pack.name} />{/if}
                <span class="pack-detail">
                  <bdi id={`${packLabel}-name`} class="pack-name name-original">{pack.name}</bdi>
                  {#if facts}<span id={`${packLabel}-facts`} class="pack-facts">{facts}</span>{/if}
                  <span id={`${packLabel}-path`} class="row-path mono" title={shownPath(pack.path)}><bdi dir="ltr">{shownPath(pack.path)}</bdi></span>
                </span>
                {#if current}<Check class="current" size={16} strokeWidth={1.5} aria-hidden="true" />{/if}
              </button>
            </li>
          {/each}
        </ul>
      {/each}
    </div>
  {/if}

  <div class="picker-tools">
    <button type="button" class="control quiet manual" aria-disabled={busy} onclick={() => pick()}>
      <FolderOpen size={16} strokeWidth={1.5} aria-hidden="true" />{text.manual}
    </button>
    {#if wb.launchers?.roots.length}
      <details class="launcher-settings">
        <summary>{text.roots}</summary>
        <ul class="root-list">
          {#each wb.launchers.roots as root (root.launcher)}
            {@const id = root.launcher}
            {@const name = launcherName(id)}
            <li>
              <div class="root-head">
                <strong class="name-original">{name}</strong>
                <span class="badge">{root.custom ? text.customRoot : root.path ? text.defaultRoot : text.noRoot}</span>
              </div>
              {#if root.path}<p class="pack-path mono" dir="ltr">{shownPath(root.path)}</p>{/if}
              {#if isLauncherId(id)}
                <div class="actions">
                  <button type="button" class="control" aria-label={`${text.chooseRoot}: ${name}`} aria-disabled={busy}
                    onclick={() => setRoot(id, false)}>{text.chooseRoot}</button>
                  {#if root.custom}
                    <button type="button" class="control quiet" aria-label={`${text.resetRoot}: ${name}`} aria-disabled={busy}
                      onclick={() => setRoot(id, true)}>{text.resetRoot}</button>
                  {/if}
                </div>
              {/if}
            </li>
          {/each}
        </ul>
      </details>
    {/if}
  </div>
</section>

<style>
  .launcher-picker { display: grid; grid-template-columns: minmax(0, 1fr); gap: 8px; min-inline-size: 0; }
  .picker-head, .picker-title, .root-head { display: flex; align-items: center; flex-wrap: wrap; gap: 4px 8px; }
  .picker-head { justify-content: space-between; }
  .picker-title { color: var(--fg); font-size: var(--text-base); font-weight: 650; }
  .picker-status, .group-name, .pack-path { color: var(--fg-muted); font-size: var(--text-xs); }
  .picker-status, .picker-error { padding: 8px; border-radius: var(--radius-control); }
  .picker-status { background: var(--bg-deep); }
  .picker-error { background: var(--danger-soft); }
  .picker-error pre { margin-block-start: 4px; }
  .pack-list {
    display: grid;
    align-content: start;
    gap: 4px;
    max-block-size: min(22rem, 40vh);
    overflow: auto;
    padding: 4px;
    border: 1px solid var(--line-soft);
    border-radius: var(--radius-card);
    background: var(--bg-deep);
  }
  .compact .pack-list { max-block-size: min(15rem, 36vh); }
  .compact .picker-title { font-size: var(--text-sm); }
  .group-name { padding-inline: 8px; font-weight: 600; }
  .group-packs { display: grid; gap: 4px; }
  .group-packs:not(:last-child) { margin-block-end: 4px; }
  .pack-row {
    --mark-size: 32px;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    align-items: center;
    gap: 10px;
    width: 100%;
    min-block-size: 44px;
    padding: 8px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--fg);
    text-align: start;
  }
  .pack-row:not([aria-disabled='true']):hover { border-color: var(--line-strong); background: var(--surface-2); }
  .pack-row[aria-current='true'] { border-color: var(--cream); }
  .pack-row:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .pack-row :global(.current) { color: var(--ok); }
  .pack-icon { width: 32px; height: 32px; border-radius: var(--radius-control); object-fit: cover; }
  .pack-detail { display: grid; gap: 1px; min-width: 0; }
  .pack-name { font-weight: 600; overflow-wrap: anywhere; }
  .pack-facts { color: var(--fg-2); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
  /* Long paths lose their start, never the instance folder at the end. */
  .row-path { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; direction: rtl; text-align: left; color: var(--fg-muted); font-size: var(--text-xs); }
  .pack-path { display: block; font-weight: 400; }
  .picker-tools { display: grid; justify-items: start; gap: 4px; }
  .manual { text-align: start; }
  .launcher-settings { width: 100%; min-inline-size: 0; }
  .launcher-settings summary {
    padding: 8px;
    border-radius: var(--radius-control);
    color: var(--fg-2);
    font-size: var(--text-xs);
    font-weight: 600;
    cursor: pointer;
  }
  .launcher-settings summary:hover { background: var(--surface-2); }
  .root-list { display: grid; gap: 8px; padding-block-start: 4px; }
  .root-list li { display: grid; grid-template-columns: minmax(0, 1fr); gap: 4px; padding: 8px; border: 1px solid var(--line); border-radius: var(--radius-control); }
  .launcher-picker button[aria-disabled='true'] { opacity: 0.65; cursor: default; }
</style>
