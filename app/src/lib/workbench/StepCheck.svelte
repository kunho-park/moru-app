<script lang="ts">
  import { Check, CircleAlert, Download, ExternalLink, Globe, LoaderCircle, Package } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { Flow, Problem } from './flow';
  import { flowCopy, fmt, kindLabel, problemText } from './flowCopy';
  import { priceNote } from './flowView';
  import type { Locale, TextKind } from './ipc';
  import LanguageSelects from './LanguageSelects.svelte';
  import { loaderLabel } from './launcherCopy';
  import PackAvatar from './PackAvatar.svelte';
  import ProgressBar from './ProgressBar.svelte';
  import RawError from './RawError.svelte';
  import SharedMapView from './SharedMapView.svelte';

  let { flow, locale }: { flow: Flow; locale: Locale } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let check = $derived(flow.check);
  let num = $derived(new Intl.NumberFormat(locale));
  let packMenuOpen = $state(false);

  let packMeta = $derived.by(() => {
    if (!check) return '';
    const p = check.pack;
    return [p.version, loaderLabel(p.loader, p.minecraft), p.minecraft ? `MC ${p.minecraft}` : null].filter(Boolean).join(' · ');
  });

  function foundEntries(found: Partial<Record<TextKind, number>>): { kind: TextKind; count: number }[] {
    return (Object.entries(found) as [TextKind, number][])
      .filter(([, count]) => count > 0)
      .sort((a, b) => b[1] - a[1])
      .map(([kind, count]) => ({ kind, count }));
  }
</script>

{#if check}
  <main class="stage-wrap is-centered">
    <div class="split-stage is-middle stage-enter">
      <section class="split-left">
        <div class="pack-anchor">
          <PackAvatar name={check.pack.name} icon={check.pack.icon} map={check.pack.map} size="lg" />
          <div class="pack-anchor-text">
            <span class="pack-anchor-name name-original" title={check.pack.name}>{check.pack.name}</span>
            {#if packMeta}<span class="fact-line">{packMeta}</span>{/if}
          </div>
        </div>

        {#if check.state === 'checking'}
          <h1 class="hero-title">{t.checkingTitle}</h1>
          <div class="progress-stack">
            <ProgressBar value={check.total ? check.done / check.total : null} label={t.checkingTitle} />
            <p class="fact-line">
              {check.total != null
                ? fmt(t.checkingFiles, { done: num.format(check.done), total: num.format(check.total) })
                : fmt(t.checkingCounted, { done: num.format(check.done) })}
            </p>
          </div>
          <div class="action-bar">
            <button type="button" class="btn btn-secondary" onclick={() => flow.cancelCheck()}>{base.cancel}</button>
          </div>

        {:else if check.state === 'languages'}
          <h1 class="hero-title">{t.languagesTitle}</h1>
          <div class="action-bar">
            <button type="button" class="btn btn-secondary" onclick={() => flow.go('packs')}>{t.pickOtherPack}</button>
          </div>

        {:else if check.state === 'shared'}
          {@const shared = check.shared}
          <h1 class="hero-title">{t.sharedTitle}</h1>
          <p class="fact-line">
            {#if shared.exact}
              {fmt(t.sharedExact, {
                version: shared.modpack_version,
                files: num.format(shared.files ?? 0),
                downloads: num.format(shared.downloads ?? 0),
              })}
            {:else}
              {fmt(t.sharedOlder, { version: shared.modpack_version, files: num.format(shared.files ?? 0) })}
            {/if}
          </p>

          {@render problem(check.problem)}

          {#if check.taking}
            {@const label = check.taking === 'applying' ? t.takingApplying : t.takingDownload}
            <div class="progress-stack" role="status">
              <ProgressBar value={null} {label} />
              <p class="fact-line">{label}</p>
            </div>
          {:else}
            <div class="action-bar">
              <button type="button" class="btn btn-lg btn-primary" onclick={() => void flow.takeShared()}>
                {#if shared.lock}<Download size={18} aria-hidden="true" />{t.takeSharedCta}
                {:else}<ExternalLink size={18} aria-hidden="true" />{t.takeOnSite}{/if}
              </button>
              <button type="button" class="btn btn-ghost" onclick={() => flow.translateAnyway()}>
                {t.translateAnywayCta}
              </button>
            </div>
          {/if}

        {:else if check.state === 'shared_map'}
          <SharedMapView {flow} {locale} view={check} part="action" />

        {:else if check.state === 'nothing'}
          {@const { job, fresh } = check}
          {@const lines = num.format(fresh?.lines ?? 0)}
          <h1 class="hero-title">
            {fresh ? fmt(t.freshTitle, { lines })
              : check.why === 'translated' ? t.nothingTranslatedTitle
              : check.why === 'existing' ? t.nothingExistingTitle
              : t.nothingEmptyTitle}
          </h1>
          {@render problem(check.problem)}
          <div class="commit-block">
            <div class="action-bar">
              {#if job}
                {@const label = job.applied || job.pack.map || job.pack.zip ? t.openDoneJob : t.putInGameNow}
                {#if fresh}
                  <button type="button" class="btn btn-lg btn-primary" onclick={() => void flow.translateFresh()}>
                    {fmt(t.freshCta, { lines })}
                  </button>
                  <button type="button" class="btn btn-ghost" onclick={() => flow.openJob(job.id)}>{label}</button>
                {:else}
                  <button type="button" class="btn btn-lg btn-primary" onclick={() => flow.openJob(job.id)}>{label}</button>
                  {#if check.taken}
                    <button type="button" class="btn btn-ghost" onclick={() => flow.translateAnyway()}>{t.translateAnywayCta}</button>
                  {/if}
                  <button type="button" class="btn btn-ghost" onclick={() => flow.go('packs')}>{t.pickOtherPack}</button>
                {/if}
              {:else}
                {#if check.pack.map && check.why === 'empty'}
                  <div class="pack-menu-wrap">
                    <button type="button" class="btn btn-lg btn-primary" aria-expanded={packMenuOpen} onclick={() => (packMenuOpen = !packMenuOpen)}>
                      <Package size={17} aria-hidden="true" />{t.mapPackPickCta}
                    </button>
                    {#if packMenuOpen}
                      <div class="pack-popover" role="dialog" aria-label={t.mapPackPickTitle}>
                        <button type="button" class="pack-option" onclick={() => { packMenuOpen = false; void flow.chooseMapPack?.(true); }}>
                          <strong>ZIP</strong>
                          <span>{t.mapPackZipDesc}</span>
                        </button>
                        <button type="button" class="pack-option" onclick={() => { packMenuOpen = false; void flow.chooseMapPack?.(false); }}>
                          <strong>{t.mapPackFolder}</strong>
                          <span>{t.mapPackFolderDesc}</span>
                        </button>
                      </div>
                    {/if}
                  </div>
                  <button type="button" class="btn btn-ghost" onclick={() => flow.go('packs')}>{t.pickOtherPack}</button>
                {:else}
                  <button type="button" class="btn btn-lg btn-primary" onclick={() => flow.go('packs')}>{t.pickOtherPack}</button>
                {/if}
              {/if}
            </div>
            {#if fresh}<p class="action-note">{priceNote(fresh.cost, locale, t)}</p>{/if}
          </div>

        {:else if check.state === 'failed'}
          <h1 class="hero-title">{t.checkFailedTitle}</h1>
          <p class="sub-copy">{problemText(check.problem.code, t)}</p>
          <RawError detail={check.problem.detail} label={t.rawDetails} />
          <div class="action-bar">
            <button type="button" class="btn btn-lg btn-primary" onclick={() => void flow.checkAgain()}>{t.checkAgain}</button>
            <button type="button" class="btn btn-ghost" onclick={() => flow.go('packs')}>{t.pickOtherPack}</button>
          </div>
        {/if}
      </section>

      <section class="split-right">
        {#if check.state === 'checking'}
          {@const items = foundEntries(check.found)}
          <div class="plate-list">
            {#if items.length > 0}
              {#each items as item (item.kind)}
                <div class="kv-row">
                  <span class="kv-key">{kindLabel(item.kind, base)}</span>
                  <span class="kv-val">{num.format(item.count)} {base.files}</span>
                </div>
              {/each}
            {:else}
              <div class="kv-row">
                <span class="kv-key">{t.checkingTitle}</span>
                <span class="kv-val"><LoaderCircle size={15} class="spin" aria-hidden="true" /></span>
              </div>
            {/if}
          </div>

        {:else if check.state === 'shared'}
          <div class="plate plate-pad shared-card">
            <div class="shared-head">
              <span class="pill pill-sage"><Globe size={13} aria-hidden="true" />moru.gg</span>
              {#if check.shared.exact}<span class="pill pill-cream"><Check size={12} aria-hidden="true" />{check.shared.modpack_version}</span>{/if}
            </div>
            <p class="shared-strong">{check.shared.lock ? t.sharedCostFree : t.priceFree}</p>
            <p class="fact-line">{fmt(t.sharedInstead, { lines: num.format(check.lines) })}</p>
          </div>

        {:else if check.state === 'shared_map'}
          <SharedMapView {flow} {locale} view={check} part="facts" />

        {:else if check.state === 'nothing'}
          <div class="stat-grid">
            {#if check.fresh}
              <div class="stat-cell">
                <span class="stat-label">{t.sharedMapLeft}</span>
                <span class="stat-num is-ok">{num.format(check.fresh.lines)}</span>
              </div>
              <div class="stat-cell">
                <span class="stat-label">{t.statLines}</span>
                <span class="stat-num">{num.format(check.lines)}</span>
              </div>
            {:else}
              <div class="stat-cell">
                <span class="stat-label">{base.files}</span>
                <span class="stat-num">{num.format(check.files)}</span>
              </div>
              <div class="stat-cell">
                <span class="stat-label">{t.statLines}</span>
                <span class="stat-num">{num.format(check.lines)}</span>
              </div>
            {/if}
          </div>

        {:else if check.state === 'failed'}
          <div class="notice-box is-danger">
            <CircleAlert size={20} class="danger-text" aria-hidden="true" />
            <div class="notice-box-body">
              <strong class="notice-box-title">{check.pack.name}</strong>
              <p class="notice-box-sub mono">{check.pack.path}</p>
            </div>
          </div>
        {/if}

        {#if check.state === 'languages' || check.state === 'failed' || (check.state === 'nothing' && !check.job)}
          <div class="plate-list">
            <LanguageSelects {flow} source={check.source} target={check.target} {locale} />
          </div>
        {/if}
      </section>
    </div>
  </main>
{/if}

{#snippet problem(what: Problem | null)}
  {#if what}
    <div class="notice-box is-danger" role="alert">
      <CircleAlert size={18} class="danger-text" aria-hidden="true" />
      <div class="notice-box-body">
        <strong class="notice-box-title">{problemText(what.code, t, what.detail)}</strong>
        <RawError detail={what.detail} label={t.rawDetails} />
      </div>
    </div>
  {/if}
{/snippet}

<style>
  .pack-anchor { display: flex; align-items: center; gap: 14px; min-width: 0; }
  .pack-anchor-text { display: flex; flex-direction: column; gap: 3px; min-width: 0; }
  .pack-anchor-name { font-size: var(--fs-md); font-weight: 650; color: var(--fg); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .progress-stack { display: flex; flex-direction: column; gap: 10px; max-width: 440px; }
  .commit-block { display: flex; flex-direction: column; gap: 8px; }
  .sub-copy { margin: 0; color: var(--fg-2); font-size: var(--fs-base); line-height: var(--leading-body); }
  .shared-card { display: flex; flex-direction: column; gap: 12px; }
  .shared-head { display: flex; align-items: center; gap: 8px; }
  .shared-strong { margin: 0; font-size: var(--fs-md); font-weight: 650; color: var(--fg); }
  .pack-menu-wrap { position: relative; }
  .pack-popover {
    position: absolute;
    inset: calc(100% + 6px) auto auto 0;
    z-index: 20;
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
  .pack-option { display: flex; flex-direction: column; gap: 2px; padding: 10px 12px; border-radius: var(--radius-control); min-height: 44px; }
  .pack-option:hover { background: var(--surface-2); }
  .pack-option strong { font-size: var(--fs-sm); color: var(--fg); }
  .pack-option span { font-size: var(--fs-xs); color: var(--fg-muted); }
</style>
