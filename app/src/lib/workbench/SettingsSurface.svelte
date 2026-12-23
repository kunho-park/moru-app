<script lang="ts">
  import { BookOpen, Cable, Cpu, FolderOpen, Globe, HardDrive, Image as ImageIcon, Keyboard, Languages, Share2, SlidersHorizontal, Wrench } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import { flowCopy } from './flowCopy';
  import GlossaryTerms from './GlossaryTerms.svelte';
  import type { LauncherId, Settings, Storage } from './ipc';
  import { launcherName, launcherText } from './launcherCopy';
  import Participation from './Participation.svelte';
  import Preferences from './Preferences.svelte';
  import { displayBytes } from './publication';
  import { settingsCopy } from './settingsCopy';
  import { jobName, type WorkbenchState } from './state.svelte';
  import type { ThemePreference } from './theme.svelte';

  export type SettingsTab = 'general' | 'ai' | 'share' | 'glossary' | 'models' | 'translation' | 'storage';

  let {
    wb,
    theme,
    initialTab = 'general',
    settingsOverride = null,
    onOpenExport,
    onOpenPictures,
    onOpenToolbox,
    onOpenSetup,
  }: {
    wb: WorkbenchState;
    theme: ThemePreference;
    initialTab?: SettingsTab;
    settingsOverride?: Settings | null;
    onOpenExport?: () => void;
    onOpenPictures?: () => void;
    onOpenToolbox?: () => void;
    onOpenSetup?: () => void;
  } = $props();

  let tab = $state<SettingsTab>(untrack(() => initialTab));
  let f = $derived(flowCopy(wb.locale));
  let sc = $derived(settingsCopy[wb.locale]);
  let lt = $derived(launcherText(wb.locale));
  let activeSettings = $derived(settingsOverride ?? wb.settings);

  const basicNav = [
    ['general', Globe],
    ['ai', Cable],
    ['share', Share2],
    ['glossary', BookOpen],
  ] as const;

  const advNav = [
    ['models', Cpu],
    ['translation', Languages],
    ['storage', HardDrive],
  ] as const;

  const shortcuts = [
    ['2', 'review'],
    ['E', 'export'],
    ['U', 'publish'],
    ['.', 'pause'],
    ['M', 'models'],
    [',', 'settings'],
  ] as const;

  const launcherOrder: LauncherId[] = ['curseforge', 'modrinth', 'prism', 'multimc'];

  let labels = $derived<Record<SettingsTab, string>>({
    general: f.setNavGeneral,
    ai: f.setNavAi,
    share: f.setNavShare,
    glossary: f.setNavGlossary,
    models: f.setNavModels,
    translation: f.setNavTranslation,
    storage: f.setNavStorage,
  });

  let kept = $state.raw<Storage | null>(null);
  let clearing = $state(false);
  async function readStorage() {
    try { kept = await wb.client.call('storage', {}); }
    catch (error) { wb.notify('error', error); }
  }
  // Counted when the page opens: jobs grow it meanwhile.
  $effect(() => { if (tab === 'storage' && wb.connection === 'connected') untrack(() => void readStorage()); });
  async function clearCache() {
    clearing = true;
    try { await wb.client.call('clear_cache', {}); await readStorage(); }
    catch (error) { wb.notify('error', error); }
    finally { clearing = false; }
  }

  function launcherRoot(id: LauncherId) {
    return wb.launchers?.roots.find((root) => root.launcher === id) ?? { launcher: id, path: null, custom: false };
  }
</script>

<section class="settings-grid stage-enter" aria-label={wb.text.settings}>
  <nav class="settings-nav" aria-label={wb.text.settings}>
    <div class="settings-group-label">{f.setGroupBasic}</div>
    {#each basicNav as [key, Icon] (key)}
      <button type="button" class={['settings-nav-btn', { 'is-active': tab === key }]}
        aria-current={tab === key ? 'page' : undefined} onclick={() => (tab = key)}>
        <Icon size={16} strokeWidth={1.6} aria-hidden="true" />
        <span>{labels[key]}</span>
      </button>
    {/each}

    <div class="settings-group-label">{f.setGroupAdv}</div>
    {#each advNav as [key, Icon] (key)}
      <button type="button" class={['settings-nav-btn', { 'is-active': tab === key }]}
        aria-current={tab === key ? 'page' : undefined} onclick={() => (tab = key)}>
        <Icon size={16} strokeWidth={1.6} aria-hidden="true" />
        <span>{labels[key]}</span>
      </button>
    {/each}
  </nav>

  <div class="settings-main">
    <h1 class="hero-title-sm">{labels[tab]}</h1>

    {#if tab === 'general'}
      {#if activeSettings}
        <Preferences {wb} settings={activeSettings} {theme} mode="settings" />
      {/if}

      <section class="plate plate-pad about-card" aria-label={f.setAbout}>
        <div class="kv-list">
          <div class="kv-row">
            <span class="kv-key">{f.setVersion}</span>
            <span class="kv-val mono">moru {wb.version || __APP_VERSION__}</span>
          </div>
          <div class="kv-row">
            <span class="kv-key">{wb.text.reopenSetup}</span>
            <button type="button" class="btn btn-sm btn-secondary" disabled={!!wb.live || wb.attaching || wb.scanning}
              onclick={() => onOpenSetup ? onOpenSetup() : wb.reopenSetup()}>
              {wb.text.reopenSetup}
            </button>
          </div>
        </div>
      </section>

    {:else if tab === 'ai'}
      {#if activeSettings}
        <Preferences {wb} settings={activeSettings} {theme} mode="ai" />
      {/if}

    {:else if tab === 'share'}
      <div class="section-stack">
        <DiscordAccount {wb} primary />
        <div class="plate plate-pad">
          <Participation {wb} />
        </div>
      </div>

    {:else if tab === 'glossary'}
      <div class="plate plate-pad">
        <GlossaryTerms {wb} />
      </div>

    {:else if tab === 'models'}
      {#if activeSettings}
        <Preferences {wb} settings={activeSettings} {theme} mode="models" />
      {/if}

    {:else if tab === 'translation'}
      {#if activeSettings}
        <Preferences {wb} settings={activeSettings} {theme} mode="translation" />
      {/if}

    {:else if tab === 'storage'}
      <div class="section-stack">
        <section class="plate plate-pad sub-section">
          <h2 class="section-title">{lt.roots}</h2>
          <div class="kv-list">
            {#each launcherOrder as id (id)}
              {@const root = launcherRoot(id)}
              <div class="kv-row launcher-row">
                <div class="launcher-info">
                  <strong>{launcherName(id)}</strong>
                  <span class={['fact-line', { mono: Boolean(root.path) }]}>{root.path ?? lt.noRoot}</span>
                </div>
                <div class="action-bar">
                  <button type="button" class="btn btn-sm btn-secondary" disabled={wb.launcherBusy || wb.connection !== 'connected'}
                    onclick={() => void wb.setLauncherRoot(id, false)}>
                    <FolderOpen size={14} aria-hidden="true" />{lt.chooseRoot}
                  </button>
                  {#if root.custom}
                    <button type="button" class="btn btn-sm btn-ghost" disabled={wb.launcherBusy || wb.connection !== 'connected'}
                      onclick={() => void wb.setLauncherRoot(id, true)}>
                      {lt.resetRoot}
                    </button>
                  {/if}
                </div>
              </div>
            {/each}
          </div>
        </section>

        {#if kept}
          <section class="plate plate-pad sub-section">
            <h2 class="section-title">{f.setData}</h2>
            <div class="kv-list">
              <div class="kv-row launcher-row">
                <div class="launcher-info">
                  <strong>{displayBytes(kept.bytes, wb.locale)}</strong>
                  <span class="fact-line mono">{kept.folder}</span>
                </div>
                <button type="button" class="btn btn-sm btn-secondary" onclick={() => { wb.client.call('open_data_folder', {}).catch(error => wb.notify('error', error)); }}>
                  <FolderOpen size={14} aria-hidden="true" />{f.setOpenData}
                </button>
              </div>
              <div class="kv-row launcher-row">
                <div class="launcher-info"><strong>{f.setLogs}</strong></div>
                <button type="button" class="btn btn-sm btn-secondary" onclick={() => { wb.client.call('open_logs', {}).catch(error => wb.notify('error', error)); }}>
                  <FolderOpen size={14} aria-hidden="true" />{f.setOpenData}
                </button>
              </div>
              <div class="kv-row launcher-row">
                <div class="launcher-info">
                  <strong>{f.setCache}</strong>
                  <span class="fact-line">{displayBytes(kept.cache_bytes, wb.locale)}</span>
                </div>
                <button type="button" class="btn btn-sm btn-secondary" disabled={clearing || !kept.cache_bytes} onclick={clearCache}>{f.setClearCache}</button>
              </div>
            </div>
          </section>
        {/if}

        <section class="plate plate-pad sub-section">
          <h2 class="section-title">{wb.text.toolbox}</h2>
          <div class="action-bar">
            <button type="button" class="btn btn-sm btn-secondary" onclick={() => onOpenToolbox ? onOpenToolbox() : wb.open('toolbox')}>
              <Wrench size={15} aria-hidden="true" />{f.setOpenToolbox}
            </button>
            <button type="button" class="btn btn-sm btn-secondary" onclick={() => onOpenPictures ? onOpenPictures() : wb.open('pictures')}>
              <ImageIcon size={15} aria-hidden="true" />{f.setOpenPictures}
            </button>
            {#if wb.job?.state === 'completed'}
              <button type="button" class="btn btn-sm btn-secondary" onclick={() => onOpenExport ? onOpenExport() : wb.open('export')}>
                <SlidersHorizontal size={15} aria-hidden="true" />{wb.text.exportOpen} · {jobName(wb.job)}
              </button>
            {/if}
          </div>
        </section>

        <section class="plate plate-pad sub-section">
          <h2 class="section-title shortcut-head"><Keyboard size={17} aria-hidden="true" />{sc.shortcuts}</h2>
          <div class="kv-list">
            {#each shortcuts as [key, label] (key)}
              <div class="kv-row">
                <span class="kv-key">{wb.text[label]}</span>
                <kbd class="kbd">Ctrl / ⌘ + {key}</kbd>
              </div>
            {/each}
          </div>
        </section>
      </div>
    {/if}
  </div>
</section>

<style>
  .settings-grid { display: grid; grid-template-columns: 212px minmax(0, 1fr); gap: 28px; align-items: start; width: 100%; }
  .settings-nav { display: flex; flex-direction: column; gap: 3px; }
  .settings-group-label { font-size: var(--fs-xs); font-weight: 650; color: var(--fg-subtle); padding: 14px 14px 4px; letter-spacing: 0.02em; }
  .settings-group-label:first-child { padding-top: 2px; }
  .settings-nav-btn {
    display: flex;
    align-items: center;
    gap: 10px;
    min-height: 42px;
    padding: 0 14px;
    border-radius: var(--radius-control);
    font-size: var(--fs-sm);
    font-weight: 550;
    color: var(--fg-2);
    white-space: nowrap;
  }
  .settings-nav-btn:hover { background: var(--surface); color: var(--fg); }
  .settings-nav-btn.is-active { background: var(--surface-2); color: var(--fg); font-weight: 650; }
  .settings-nav-btn :global(svg) { color: var(--fg-muted); flex: none; }
  .settings-nav-btn.is-active :global(svg) { color: var(--cream); }

  .settings-main { display: flex; flex-direction: column; gap: 18px; min-width: 0; }
  .section-stack { display: flex; flex-direction: column; gap: 16px; }
  .sub-section { display: flex; flex-direction: column; gap: 12px; }
  .about-card { padding: 6px 16px; }
  .kv-list { display: flex; flex-direction: column; }
  .kv-list > .kv-row { padding-inline: 0; border-top: 1px solid var(--line-soft); }
  .kv-list > .kv-row:first-child { border-top: none; }
  .launcher-row { flex-wrap: wrap; }
  .launcher-info { display: flex; flex-direction: column; gap: 2px; min-width: 0; }
  .launcher-info strong { font-size: var(--fs-sm); color: var(--fg); }
  .shortcut-head { display: inline-flex; align-items: center; gap: 8px; }

  @media (max-width: 960px) {
    .settings-grid { grid-template-columns: 180px minmax(0, 1fr); gap: 18px; }
  }
  @media (max-width: 780px) {
    .settings-grid { grid-template-columns: minmax(0, 1fr); gap: 14px; }
    .settings-nav { flex-direction: row; flex-wrap: wrap; }
    .settings-group-label { display: none; }
  }
  :global([data-text-scale='200']) .settings-grid { grid-template-columns: minmax(0, 1fr); }
</style>
