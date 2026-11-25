<script lang="ts">
  import { Unplug } from '@lucide/svelte';
  import Conversation from './Conversation.svelte';
  import Dialogs from './Dialogs.svelte';
  import Notice from './Notice.svelte';
  import Panel from './Panel.svelte';
  import SettingsSurface from './SettingsSurface.svelte';
  import Setup from './Setup.svelte';
  import Sidebar from './Sidebar.svelte';
  import TitleBar from './TitleBar.svelte';
  import { shortcuts, type Command } from './commands';
  import type { WorkbenchState } from './state.svelte';

  let { wb, interactive }: { wb: WorkbenchState; interactive: boolean } = $props();
  let surface = $derived(wb.dialog?.kind === 'settings' || wb.dialog?.kind === 'models' ? wb.dialog.kind : null);
  const byKey = Object.fromEntries(Object.entries(shortcuts).map(([command, key]) => [key.toLowerCase(), command])) as Record<string, Command>;

  function shortcutsPressed(event: KeyboardEvent) {
    if (!interactive || wb.setup || wb.connection !== 'connected' || wb.dialog || document.querySelector('dialog[open]') ||
      event.defaultPrevented || event.repeat || event.isComposing || event.keyCode === 229 || !(event.ctrlKey || event.metaKey) ||
      event.altKey || event.shiftKey) return;
    const command = byKey[event.key.toLowerCase()];
    if (!command) return;
    event.preventDefault();
    wb.doCommand(command);
  }
</script>

<svelte:window onkeydown={shortcutsPressed} />

<div class="workbench-shell">
  <TitleBar {wb} />
  {#if wb.connection === 'connected' && wb.setup}
    <Setup {wb} />
  {:else if wb.connection === 'connected'}
    <div class={['workbench-grid', { collapsed: !surface && wb.inspectorCollapsed, reviewing: !surface && wb.pane === 'review', choosing: surface || (!wb.job && !wb.folder && !wb.live) }]}>
      <Sidebar {wb} />
      {#if surface}
        {#key surface}<SettingsSurface {wb} mode={surface} onclose={() => wb.close()} />{/key}
      {:else}
        <Conversation {wb} />
        {#if wb.job || wb.folder || wb.live}<Panel {wb} />{/if}
      {/if}
    </div>
    {#if wb.dialog && !surface}
      {#key wb.dialog}<Dialogs {wb} request={wb.dialog} />{/key}
    {/if}
  {:else}
    <main class="standalone">
      {#if wb.connection === 'loading'}
        <p class="factline" role="status">{wb.text.loading}</p>
      {:else}
        <div class="record-card stack">
          <div class="actions"><Unplug size={18} strokeWidth={1.5} class="warning-text" /><h1 class="font-semibold">{wb.text.offline}</h1></div>
          {#if wb.bootProblem}
            <details class="detail-text">
              <summary>{wb.text.raw}</summary>
              <pre class="raw-error mono">{wb.bootProblem}</pre>
            </details>
          {/if}
          {#if wb.connection === 'offline'}
            <p class="factline">{wb.text.browserOnly}</p>
          {:else}
            <div><button type="button" class="control primary" onclick={() => wb.initialize()}>{wb.text.retry}</button></div>
          {/if}
        </div>
      {/if}
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
    </main>
  {/if}
</div>

<style>
  .standalone { display: grid; align-content: start; gap: 12px; width: min(100%, 680px); margin-inline: auto; padding: 32px 20px; }
</style>
