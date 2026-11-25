<script lang="ts">
  import { Globe } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';
  import { locales } from './copy';
  import type { Locale } from './ipc';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let saving = $state(false);

  async function changeLanguage(event: Event & { currentTarget: HTMLSelectElement }) {
    const select = event.currentTarget;
    saving = true;
    try { await wb.setLanguage(select.value as Locale); }
    catch (error) { select.value = wb.locale; wb.notify('error', error); }
    finally { saving = false; }
  }
</script>

<header data-titlebar class="flex min-w-0 items-center gap-2.5 border-b border-line-soft bg-bg-deep pl-3.5 text-xs text-fg-muted">
  <AnvilMark data-title-mark class="h-4 w-[22px] flex-none text-cream" />
  <b data-title-name class="text-sm font-semibold text-fg">moru</b>
  <span aria-hidden="true">/</span>
  <span class="truncate">{wb.setup ? wb.text.setup : wb.job ? jobName(wb.job) : wb.text.workbench}</span>
  <div class="ml-auto flex shrink-0 items-center gap-2 pr-3">
    {#if wb.previewBuild}<span class="badge warn">{wb.text.previewBuild}</span>{/if}
    {#if wb.client.kind === 'bridge' && wb.connection === 'connected'}
      <span class="badge hidden sm:inline-flex">{wb.text.bridge}</span>
    {/if}
    {#if wb.version}<span class="mono hidden sm:inline">{wb.version}</span>{/if}
    <label class="flex items-center gap-1.5">
      <Globe size={14} strokeWidth={1.5} aria-hidden="true" />
      <select aria-label={wb.text.language} class="rounded-control bg-bg-deep text-fg-2" value={wb.locale}
        onchange={changeLanguage} disabled={saving || wb.connection === 'loading'}>
        {#each Object.entries(locales) as [code, label] (code)}
          <option value={code}>{label}</option>
        {/each}
      </select>
    </label>
  </div>
</header>
