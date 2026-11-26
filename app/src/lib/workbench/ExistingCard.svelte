<script lang="ts">
  import { ArrowRight, ExternalLink } from '@lucide/svelte';
  import type { ExistingTranslation } from './ipc';
  import type { WorkbenchState } from './state.svelte';

  let { wb, found }: { wb: WorkbenchState; found: ExistingTranslation } = $props();
  const id = $props.id();
  let site = $derived(wb.webOrigin?.replace(/^https?:\/\//, '').replace(/\/$/, '') || 'moru.gg');
  // As the site's own pages write them: v1.10.1 · 파일 2개 · 받기 1,234.
  let facts = $derived([
    /^\d/.test(found.modpack_version) ? `v${found.modpack_version}` : found.modpack_version,
    found.files == null ? null : wb.text.existingFiles.replace('{n}', wb.number(found.files)),
    found.downloads == null ? null : wb.text.existingDownloads.replace('{n}', wb.number(found.downloads)),
  ].filter(fact => fact !== null));
  let opening = $state(false);

  async function open() {
    opening = true;
    try { await wb.existing.open(found); }
    catch (error) { wb.notify('error', error); }
    finally { opening = false; }
  }
</script>

<!-- In the start row's place until 그래도 번역: one made for this version is fetched, not paid for again. -->
<div class="existing-dock">
  <section class="existing-card" tabindex="-1" data-translation-setup aria-labelledby={`${id}-title`}>
    <p class="factline">
      <strong id={`${id}-title`}>{found.exact ? wb.text.existingOnSite.replace('{site}', site) : wb.text.existingEarlier}</strong>
      {#each facts as fact (fact)}<span>{fact}</span>{/each}
    </p>
    <div class="existing-actions">
      <button type="button" class={['control', found.exact ? 'quiet' : 'primary']} onclick={() => wb.translateAnyway()}>
        {wb.text.translateAnyway}<ArrowRight size={15} strokeWidth={1.5} aria-hidden="true" />
      </button>
      <button type="button" class={['control', found.exact ? 'primary' : 'quiet']} title={found.url} disabled={opening} onclick={open}>
        <ExternalLink size={15} strokeWidth={1.5} aria-hidden="true" />{wb.text.existingGet}
      </button>
    </div>
  </section>
</div>

<style>
  /* Docked where the start row sits, so the choice stays in reach in a small window. */
  .existing-dock { position: sticky; bottom: 0; z-index: 2; container-type: inline-size; padding-block: 8px; background: var(--bg); }
  .existing-card { display: grid; gap: 8px; padding: 8px 8px 8px 12px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  .existing-card:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .existing-card .factline { min-width: 0; }
  .existing-card strong { overflow-wrap: anywhere; }
  .existing-actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 4px 8px; }
  .existing-actions .control { min-height: 44px; padding-inline: 16px; }
  @container (min-width: 620px) {
    .existing-card { grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 12px; }
  }
</style>
