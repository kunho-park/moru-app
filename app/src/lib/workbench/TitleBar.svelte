<script lang="ts">
  import { Globe, Minus, Square, X } from '@lucide/svelte';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import AnvilMark from './AnvilMark.svelte';
  import { locales } from './copy';
  import type { Locale } from './ipc';
  import { jobName, type WorkbenchState } from './state.svelte';
  import UpdateChip from './UpdateChip.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let saving = $state(false);

  let customWindow = $derived(wb.client.kind === 'native' && /Windows/i.test(navigator.userAgent));
  const labels = { ko: ['최소화','최대화 / 복원','닫기'], en: ['Minimize','Maximize / restore','Close'], ja: ['最小化','最大化 / 元に戻す','閉じる'], 'zh-CN': ['最小化','最大化 / 还原','关闭'] };
  function windowAction(action: 'minimize' | 'toggleMaximize' | 'close') {
    void getCurrentWindow()[action]().catch(error => wb.notify('error',error));
  }
  async function changeLanguage(event: Event & { currentTarget: HTMLSelectElement }) {
    const select = event.currentTarget;
    saving = true;
    try { await wb.setLanguage(select.value as Locale); }
    catch (error) { select.value = wb.locale; wb.notify('error', error); }
    finally { saving = false; }
  }
</script>

<header data-titlebar data-tauri-drag-region={customWindow ? true : undefined} class="flex min-w-0 items-center gap-2.5 border-b border-line-soft bg-bg-deep pl-3.5 text-xs text-fg-muted">
  <AnvilMark data-title-mark class="h-4 w-[22px] flex-none text-cream" />
  <b data-title-name class="text-sm font-semibold text-fg">moru</b>
  <span aria-hidden="true">/</span>
  <span class="truncate">{wb.setup ? wb.text.setup : wb.job ? jobName(wb.job) : wb.text.workbench}</span>
  <div class="ml-auto flex shrink-0 items-center gap-2 pr-3">
    <UpdateChip {wb} />
    {#if wb.previewBuild}<span class="badge warn">{wb.text.previewBuild}</span>{/if}
    {#if wb.client.kind === 'bridge' && wb.connection === 'connected'}
      <span class="badge hidden sm:inline-flex">{wb.text.bridge}</span>
    {/if}
    {#if wb.setup || wb.connection !== 'connected'}<label class="flex items-center gap-1.5">
      <Globe size={14} strokeWidth={1.5} aria-hidden="true" />
      <select aria-label={wb.text.language} class="rounded-control bg-bg-deep text-fg-2" value={wb.locale}
        onchange={changeLanguage} disabled={saving || wb.connection === 'loading'}>
        {#each Object.entries(locales) as [code, label] (code)}
          <option value={code}>{label}</option>
        {/each}
      </select>
    </label>{/if}
    {#if customWindow}
      <div class="window-actions">
        {#each [Minus, Square, X] as Icon, i (Icon)}<button type="button" aria-label={labels[wb.locale][i]} title={labels[wb.locale][i]} onclick={() => windowAction(i === 0 ? 'minimize' : i === 1 ? 'toggleMaximize' : 'close')}><Icon size={13} strokeWidth={1.5} /></button>{/each}
      </div>
    {/if}
  </div>
</header>
<style>
  .window-actions { display: flex; margin-right: -12px; }
  .window-actions button { display: grid; place-items: center; width: 46px; height: 35px; }
  .window-actions button:hover { background: var(--surface-2); color: var(--fg); }
  .window-actions button:last-child:hover { color: var(--danger); }
</style>
