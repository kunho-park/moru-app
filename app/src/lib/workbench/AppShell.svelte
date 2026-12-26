<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import type { Flow } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale, UpdateView } from './ipc';
  import { keepFocus, modal } from './focus';
  import Notice from './Notice.svelte';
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
    previewWin?: boolean;
    onOverlayChange?: (next: PageOverlay) => void;
    onChatToggle?: (open: boolean) => void;
    onHistoryToggle?: (open: boolean) => void;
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
    previewWin = undefined,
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

  // The next page starts at its top.
  $effect(() => {
    void [flow.step, overlay];
    scrollTo({ top: 0 });
  });

  const drawer = modal(() => { setChat(false); setHistory(false); });

  function handleBack() {
    if (overlay !== 'none') {
      setOverlay('none');
      return;
    }
    flow.go('packs');
  }

  function onKeydown(event: KeyboardEvent) {
    if (!interactive || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
    // A dialog on top closes itself.
    if (document.querySelector('dialog[open]')) return;
    if (event.key === 'Escape' && overlay !== 'none') { event.preventDefault(); setOverlay('none'); return; }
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
<div class="app-shell" {@attach keepFocus} ondragover={refuseDrop} ondrop={refuseDrop}>
  <TopBar
    {flow}
    {wb}
    {locale}
    {overlay}
    {chatOpen}
    {historyOpen}
    {previewUpdate}
    {previewWin}
    onBack={handleBack}
    onToggleChat={() => setChat(!chatOpen)}
    onToggleHistory={() => setHistory(!historyOpen)}
    onOpenSettings={() => setOverlay(overlay === 'settings' ? 'none' : 'settings')}
  />

  {#if wb.notice && !chatOpen}
    <div class="shell-notice"><Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} /></div>
  {/if}

  {#if overlay !== 'none' && overlayContent}
    <main class={['stage-wrap', { 'is-wide': overlay === 'review' || overlay === 'settings' || overlay === 'detail' }]}>
      {@render overlayContent(overlay)}
    </main>
  {:else if stepContent}
    {@render stepContent()}
  {/if}

  {#if (chatOpen || historyOpen) && drawerContent}
    <dialog class="scrim" aria-label={chatOpen ? t.chatTitle : t.pastWork} {@attach drawer}
      onpointerdown={(event) => { if (event.target === event.currentTarget) { setChat(false); setHistory(false); } }}>
      {#if chatOpen}
        {@render drawerContent('chat')}
      {:else if historyOpen}
        {@render drawerContent('history')}
      {/if}
    </dialog>
  {/if}

  {#if modalContent}
    {@render modalContent()}
  {/if}

  <DropArea {flow} {locale} />

  {#if toastMessage}
    <div class="toast" role="status" aria-live="polite">{toastMessage}</div>
  {/if}
</div>
