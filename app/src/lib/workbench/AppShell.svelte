<script lang="ts">
  import { FolderDown } from '@lucide/svelte';
  import { onDestroy, untrack } from 'svelte';
  import type { ChatRun, Flow, JobCard } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale, UpdateView } from './ipc';
  import type { WorkbenchState } from './state.svelte';
  import type { ThemePreference } from './theme.svelte';
  import DropArea from './DropArea.svelte';
  import TopBar, { type PageOverlay } from './TopBar.svelte';
  import type { Snippet } from 'svelte';

  export type ShellProps = {
    flow: Flow;
    wb: WorkbenchState;
    locale: Locale;
    theme: ThemePreference;
    interactive?: boolean;
    overlay?: PageOverlay;
    chatOpen?: boolean;
    historyOpen?: boolean;
    previewUpdate?: UpdateView | null;
    showV20Notice?: boolean;
    chatSample?: { user: string; reply: string; run: ChatRun } | null;
    onOverlayChange?: (next: PageOverlay) => void;
    onChatToggle?: (open: boolean) => void;
    onHistoryToggle?: (open: boolean) => void;
    onRequestExport?: (job: JobCard | null) => void;
    onRequestDelete?: (job: JobCard) => void;
    onToast?: (message: string) => void;
    stepContent?: Snippet;
    overlayContent?: Snippet<[PageOverlay]>;
    drawerContent?: Snippet<['chat' | 'history']>;
    modalContent?: Snippet;
  };

  let {
    flow,
    wb,
    locale,
    theme,
    interactive = true,
    overlay = $bindable<PageOverlay>('none'),
    chatOpen = $bindable(false),
    historyOpen = $bindable(false),
    previewUpdate = null,
    onOverlayChange,
    onChatToggle,
    onHistoryToggle,
    stepContent,
    overlayContent,
    drawerContent,
    modalContent,
  }: ShellProps = $props();

  let t = $derived(flowCopy(locale));
  let toastMessage = $state<string | null>(null);
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  $effect(() => {
    document.documentElement.lang = locale;
    theme.apply();
  });

  export function showToast(message: string) {
    toastMessage = message;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { toastMessage = null; }, 2400);
  }

  onDestroy(() => clearTimeout(toastTimer));

  $effect(() => {
    if (!flow.calls) return;
    untrack(() => { setOverlay('none'); setChat(false); setHistory(false); });
  });

  function setOverlay(next: PageOverlay) {
    overlay = next;
    onOverlayChange?.(next);
  }

  function setChat(open: boolean) {
    chatOpen = open;
    if (open) historyOpen = false;
    onChatToggle?.(open);
  }

  function setHistory(open: boolean) {
    historyOpen = open;
    if (open) chatOpen = false;
    onHistoryToggle?.(open);
  }

  function handleBack() {
    if (overlay !== 'none') {
      setOverlay('none');
      return;
    }
    flow.go('packs');
  }

  function onKeydown(event: KeyboardEvent) {
    if (!interactive || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
    if (event.key === 'Escape' && !document.querySelector('dialog[open]')) {
      if (chatOpen) { event.preventDefault(); setChat(false); return; }
      if (historyOpen) { event.preventDefault(); setHistory(false); return; }
      if (overlay !== 'none') { event.preventDefault(); setOverlay('none'); return; }
    }
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && !event.repeat) {
      const key = event.key.toLowerCase();
      if (key === ',') { event.preventDefault(); setOverlay(overlay === 'settings' ? 'none' : 'settings'); }
      else if (key === '2' && (flow.step === 'done' || wb.reviewDesk)) { event.preventDefault(); setOverlay(overlay === 'review' ? 'none' : 'review'); }
    }
  }

  /** A dropped file would open in place of the app. */
  function refuseDrop(event: DragEvent) {
    if (!event.dataTransfer?.types.includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'none';
  }
</script>

<svelte:window onkeydown={onKeydown} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="app-shell" ondragover={refuseDrop} ondrop={refuseDrop}>
  <TopBar
    {flow}
    {wb}
    {locale}
    {overlay}
    {chatOpen}
    {historyOpen}
    {previewUpdate}
    onBack={handleBack}
    onToggleChat={() => setChat(!chatOpen)}
    onToggleHistory={() => setHistory(!historyOpen)}
    onOpenSettings={() => setOverlay(overlay === 'settings' ? 'none' : 'settings')}
    onPreviewInstall={() => showToast(t.v20BannerTitle)}
  />

  {#if overlay !== 'none' && overlayContent}
    <main class={['stage-wrap', { 'is-wide': overlay === 'review' || overlay === 'settings' || overlay === 'detail' }]}>
      {@render overlayContent(overlay)}
    </main>
  {:else if stepContent}
    {@render stepContent()}
  {/if}

  {#if (chatOpen || historyOpen) && drawerContent}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="scrim" onpointerdown={(event) => { if (event.target === event.currentTarget) { setChat(false); setHistory(false); } }}>
      {#if chatOpen}
        {@render drawerContent('chat')}
      {:else if historyOpen}
        {@render drawerContent('history')}
      {/if}
    </div>
  {/if}

  {#if modalContent}
    {@render modalContent()}
  {/if}

  <DropArea {flow} {locale} />

  {#if toastMessage}
    <div class="toast" role="status" aria-live="polite">{toastMessage}</div>
  {/if}
</div>
