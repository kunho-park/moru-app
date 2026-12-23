<script lang="ts">
  import { ArrowLeft, ChevronDown, History, Languages, MessageSquare, Minus, Settings, Square, X } from '@lucide/svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import AnvilMark from './AnvilMark.svelte';
  import { locales } from './copy';
  import type { Flow, PackFacts } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale } from './ipc';
  import PackAvatar from './PackAvatar.svelte';
  import type { WorkbenchState } from './state.svelte';
  import UpdateChip from './UpdateChip.svelte';

  export type PageOverlay = 'none' | 'settings' | 'review' | 'detail';

  let {
    flow,
    wb,
    locale,
    overlay = 'none',
    chatOpen = false,
    historyOpen = false,
    onBack,
    onToggleChat,
    onToggleHistory,
    onOpenSettings,
  }: {
    flow: Flow;
    wb: WorkbenchState;
    locale: Locale;
    overlay?: PageOverlay;
    chatOpen?: boolean;
    historyOpen?: boolean;
    onBack: () => void;
    onToggleChat: () => void;
    onToggleHistory: () => void;
    onOpenSettings: () => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let customWindow = $derived(wb.client.kind === 'native' && /Windows/i.test(navigator.userAgent));
  const winLabels: Record<Locale, [string, string, string]> = {
    ko: ['최소화', '최대화 / 복원', '닫기'],
    en: ['Minimize', 'Maximize / restore', 'Close'],
    ja: ['最小化', '最大化 / 元に戻す', '閉じる'],
    'zh-CN': ['最小化', '最大化 / 还原', '关闭'],
  };

  function windowAction(action: 'minimize' | 'toggleMaximize' | 'close') {
    void getCurrentWindow()[action]().catch((error) => wb.notify('error', error));
  }

  let showBack = $derived(overlay !== 'none' || (flow.step !== 'connect' && flow.step !== 'packs'));
  let activePack = $derived.by((): PackFacts | null => {
    if (flow.step === 'check') return flow.check?.pack ?? null;
    if (flow.step === 'work') return flow.work?.job.pack ?? null;
    if (flow.step === 'done') return flow.done?.job.pack ?? null;
    // Step 3 omits the pack crumb so the pack name is shown once on screen.
    return null;
  });
  let railStep = $derived(overlay === 'none' && (flow.step === 'check' || flow.step === 'start' || flow.step === 'work' || flow.step === 'done') ? flow.step : null);
  const railOrder = ['check', 'start', 'work', 'done'] as const;
  let railIndex = $derived(railStep ? railOrder.indexOf(railStep) : -1);
  let liveJob = $derived(flow.past.find((job) => job.status === 'running' || job.status === 'finishing' || job.status === 'waiting' || job.status === 'needs'));
</script>

<header class="topbar" data-titlebar data-tauri-drag-region={customWindow ? true : undefined}>
  <div class="topbar-left">
    {#if showBack}
      <button type="button" class="back-btn" onclick={onBack}>
        <ArrowLeft size={16} strokeWidth={1.8} aria-hidden="true" />
        <span>{overlay === 'none' || flow.step === 'packs' ? t.backToPacks : t.back}</span>
      </button>
      {#if activePack && overlay === 'none'}
        <span class="crumb-pack">
          <PackAvatar name={activePack.name} icon={activePack.icon} map={activePack.map} size="sm" />
          <span class="crumb-pack-name name-original" title={activePack.name}>{activePack.name}</span>
        </span>
      {/if}
    {:else}
      <button type="button" class="brand-btn" onclick={() => flow.go('packs')}>
        <AnvilMark data-title-mark class="brand-mark" />
        <span data-title-name>moru</span>
      </button>
    {/if}
  </div>

  <div class="topbar-center">
    {#if railStep}
      <ol class="step-rail" aria-label={t.navSteps}>
        {#each railOrder as item, idx (item)}
          {#if idx > 0}<li class="step-rail-sep" aria-hidden="true"></li>{/if}
          <li class={['step-rail-item', { 'is-done': idx < railIndex, 'is-now': idx === railIndex }]} aria-current={idx === railIndex ? 'step' : undefined}>
            <span class="step-dot" aria-hidden="true"></span>
            <span>{item === 'check' ? t.stepCheck : item === 'start' ? t.stepStart : item === 'work' ? t.stepWork : t.stepDone}</span>
          </li>
        {/each}
      </ol>
    {/if}
  </div>

  <div class="topbar-right">
    <UpdateChip {wb} />
    {#if flow.step === 'connect' && overlay === 'none' && wb.settings}
      <!-- The first screen may be in a language the person does not read. -->
      <label class="lang-pick">
        <Languages size={16} strokeWidth={1.6} aria-hidden="true" />
        <select aria-label={wb.text.language} value={locale} onchange={(event) => void wb.setLanguage(event.currentTarget.value as Locale)}>
          {#each Object.entries(locales) as [code, name] (code)}<option value={code}>{name}</option>{/each}
        </select>
        <ChevronDown size={14} strokeWidth={1.7} class="lang-chevron" aria-hidden="true" />
      </label>
    {/if}
    <button type="button" class={['chrome-btn', { 'is-active': chatOpen }]} aria-expanded={chatOpen} onclick={onToggleChat} title={t.chatOpen}>
      <MessageSquare size={17} strokeWidth={1.6} aria-hidden="true" />
      <span class="chrome-label">{t.chatOpen}</span>
    </button>
    <button type="button" class={['chrome-btn', { 'is-active': historyOpen }]} aria-expanded={historyOpen} onclick={onToggleHistory} title={t.pastWork}>
      <History size={17} strokeWidth={1.6} aria-hidden="true" />
      {#if liveJob}<span class={['live-dot', { 'is-warn': liveJob.status === 'waiting' || liveJob.status === 'needs' }]} aria-hidden="true"></span>{/if}
      <span class="chrome-label">{t.pastWork}</span>
    </button>
    <button type="button" class={['chrome-btn', { 'is-active': overlay === 'settings' }]} aria-current={overlay === 'settings' ? 'page' : undefined} onclick={onOpenSettings} title={t.settings}>
      <Settings size={17} strokeWidth={1.6} aria-hidden="true" />
      <span class="chrome-label">{t.settings}</span>
    </button>
    {#if customWindow}
      <div class="window-actions">
        {#each [Minus, Square, X] as Icon, i (Icon)}
          <button type="button" aria-label={winLabels[locale][i]} title={winLabels[locale][i]}
            onclick={() => windowAction(i === 0 ? 'minimize' : i === 1 ? 'toggleMaximize' : 'close')}>
            <Icon size={14} strokeWidth={1.5} />
          </button>
        {/each}
      </div>
    {/if}
  </div>
</header>

<style>
  .topbar {
    position: sticky;
    top: 0;
    z-index: 20;
    min-height: var(--chrome-h);
    padding: 8px clamp(16px, 3vw, 32px);
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr);
    align-items: center;
    gap: 12px;
    background: var(--bg);
    border-bottom: 1px solid var(--line-soft);
  }
  .topbar-left { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .brand-btn {
    display: inline-flex;
    align-items: center;
    gap: 9px;
    min-height: 40px;
    padding: 0 8px 0 4px;
    border-radius: var(--radius-control);
    color: var(--fg);
    font-weight: 700;
    font-size: var(--fs-md);
    letter-spacing: -0.02em;
    transition: background-color var(--dur-fast) ease, transform var(--dur-fast) var(--ease-ui);
  }
  .brand-btn:hover { background: var(--surface); }
  .brand-btn:active { transform: scale(0.97); }
  .brand-btn :global(.brand-mark) { width: 22px; height: 17px; color: var(--cream); flex: none; }

  .back-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 40px;
    padding: 0 12px 0 8px;
    border-radius: var(--radius-control);
    color: var(--fg-2);
    font-size: var(--fs-sm);
    font-weight: 550;
    white-space: nowrap;
    transition: background-color var(--dur-fast) ease, color var(--dur-fast) ease, transform var(--dur-fast) var(--ease-ui);
  }
  .back-btn:hover { background: var(--surface); color: var(--fg); }
  .back-btn:active { transform: scale(0.97); }

  .crumb-pack {
    display: inline-flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding-inline-start: 10px;
    border-inline-start: 1px solid var(--line);
    color: var(--fg-muted);
    font-size: var(--fs-sm);
  }
  .crumb-pack-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; max-width: 20ch; }

  .step-rail { display: inline-flex; align-items: center; gap: 6px; list-style: none; margin: 0; padding: 0; }
  .step-rail-item { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-xs); color: var(--fg-subtle); font-weight: 500; white-space: nowrap; }
  .step-dot { width: 6px; height: 6px; border-radius: var(--radius-full); background: var(--line-strong); }
  .step-rail-item.is-done { color: var(--fg-muted); }
  .step-rail-item.is-done .step-dot { background: var(--ok); }
  .step-rail-item.is-now { color: var(--fg); font-weight: 650; }
  .step-rail-item.is-now .step-dot { width: 18px; background: var(--sage); }
  .step-rail-sep { width: 12px; height: 1px; background: var(--line); }

  .topbar-right { display: flex; align-items: center; justify-content: flex-end; gap: 4px; }
  .chrome-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    min-height: 40px;
    min-width: 40px;
    padding: 0 12px;
    border-radius: var(--radius-control);
    color: var(--fg-2);
    font-size: var(--fs-sm);
    font-weight: 520;
    white-space: nowrap;
    transition: background-color var(--dur-fast) ease, color var(--dur-fast) ease, transform var(--dur-fast) var(--ease-ui);
  }
  .chrome-btn:hover { background: var(--surface); color: var(--fg); }
  .chrome-btn:active { transform: scale(0.97); }
  .chrome-btn.is-active { background: var(--surface-2); color: var(--fg); }

  .lang-pick { position: relative; display: inline-flex; align-items: center; gap: 6px; min-height: 40px; padding-inline-start: 10px; border-radius: var(--radius-control); color: var(--fg-2); font-size: var(--fs-sm); font-weight: 520; transition: background-color var(--dur-fast) ease, color var(--dur-fast) ease; }
  .lang-pick:hover { background: var(--surface); color: var(--fg); }
  .lang-pick select { appearance: none; min-height: 40px; padding: 0 26px 0 0; border: 0; border-radius: var(--radius-control); background: transparent; color: inherit; font: inherit; cursor: pointer; }
  .lang-pick :global(.lang-chevron) { position: absolute; inset-inline-end: 8px; color: var(--fg-subtle); pointer-events: none; }
  .lang-pick option { background: var(--surface); color: var(--fg); }

  .live-dot { width: 7px; height: 7px; border-radius: var(--radius-full); background: var(--sage); flex: none; }
  .live-dot.is-warn { background: var(--warn); }

  .window-actions { display: flex; margin-inline-end: -8px; }
  .window-actions button { display: grid; place-items: center; width: 42px; height: 40px; border-radius: var(--radius-control); color: var(--fg-2); }
  .window-actions button:hover { background: var(--surface-2); color: var(--fg); }
  .window-actions button:last-child:hover { color: var(--danger); }

  @media (max-width: 960px) {
    .topbar { grid-template-columns: minmax(0, 1fr) auto; }
    .topbar-center { display: none; }
  }
  @media (max-width: 820px) {
    .topbar { min-height: 48px; padding: 6px 14px; }
    .chrome-label { display: none; }
  }
  @media (max-width: 720px) {
    .crumb-pack { display: none; }
  }
  :global([data-text-scale='200']) .topbar { grid-template-columns: minmax(0, 1fr) auto; }
  :global([data-text-scale='200']) .topbar-center,
  :global([data-text-scale='200']) .chrome-label,
  :global([data-text-scale='200']) .crumb-pack { display: none; }
</style>
