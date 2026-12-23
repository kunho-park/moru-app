<script lang="ts">
  import { Unplug } from '@lucide/svelte';
  import AppShell from './AppShell.svelte';
  import ChatDrawer from './ChatDrawer.svelte';
  import DeleteJobModal from './DeleteJobModal.svelte';
  import type { Flow, JobCard } from './flow';
  import { flowSamples } from './flowSamples';
  import FlowSteps from './FlowSteps.svelte';
  import HistoryDrawer from './HistoryDrawer.svelte';
  import ManualExportModal from './ManualExportModal.svelte';
  import Notice from './Notice.svelte';
  import PictureReview from './PictureReview.svelte';
  import Review from './Review.svelte';
  import SettingsSurface from './SettingsSurface.svelte';
  import type { WorkbenchState } from './state.svelte';
  import { ThemePreference } from './theme.svelte';
  import Toolbox from './Toolbox.svelte';
  import type { PageOverlay } from './TopBar.svelte';
  import WorkDetailView from './WorkDetailView.svelte';

  let { wb, interactive, flow: providedFlow }: {
    wb: WorkbenchState;
    interactive: boolean;
    flow?: Flow;
  } = $props();

  const theme = new ThemePreference();
  let shell = $state<AppShell>();
  let overlay = $state<PageOverlay>('none');
  let chatOpen = $state(false);
  let historyOpen = $state(false);
  let exportOpen = $state(false);
  let deleteTarget = $state<JobCard | null>(null);
  let showPictures = $state(false);
  let showToolbox = $state(false);
  let v20Dismissed = $state(false);

  // Sample flow stands in until flow.svelte.ts arrives from the core branch.
  let sampleKey = $state<keyof typeof flowSamples>('1-home');
  let fallbackFlow = $derived<Flow>({
    ...flowSamples[wb.setup ? '0-ready' : sampleKey],
    go(step) {
      if (step === 'connect') sampleKey = '0-ready';
      else sampleKey = '1-home';
      overlay = 'none';
    },
    openJob(id) {
      const target = wb.jobs.find((j) => j.id === id);
      if (target) wb.showJob(id);
      sampleKey = id.includes('hollow') ? '4-working' : '5-done';
      overlay = 'none';
    },
    async useAi() { wb.dismissSetup(); sampleKey = '1-home'; },
    later() { wb.dismissSetup(); sampleKey = '1-home'; },
    async pickPack(id) {
      sampleKey = id === 'hollow' ? '2-found-morugg' : id === 'sky' ? '3-start-updated' : '3-start';
    },
    async pickFolder() {
      if (wb.connection === 'connected') await wb.choosePack();
      else sampleKey = '3-start';
    },
    async pickMap(zip) {
      if (wb.connection === 'connected') await wb.chooseMap(zip);
      else sampleKey = '3-start-map';
    },
    translateAnyway() { sampleKey = '3-start'; },
    async takeShared() { sampleKey = '5-done'; },
    async begin() { sampleKey = '4-working'; },
  });

  let flow = $derived(providedFlow ?? fallbackFlow);
  let reviewJob = $derived(wb.job ?? wb.jobs.find((j) => j.state === 'completed') ?? null);

  $effect(() => {
    if (wb.dialog?.kind === 'settings' || wb.dialog?.kind === 'models' || wb.dialog?.kind === 'account') {
      overlay = 'settings';
      wb.close();
    } else if (wb.dialog?.kind === 'export') {
      exportOpen = true;
      wb.close();
    } else if (wb.dialog?.kind === 'pictures') {
      showPictures = true;
      wb.close();
    } else if (wb.dialog?.kind === 'toolbox') {
      showToolbox = true;
      wb.close();
    }
  });

  async function confirmDelete() {
    if (!deleteTarget) return;
    const id = deleteTarget.id;
    deleteTarget = null;
    if (wb.connection === 'connected' && wb.jobs.some((j) => j.id === id)) {
      await wb.deleteJobs([id]);
    }
  }
</script>

{#if wb.connection === 'connected' || providedFlow}
  <AppShell
    bind:this={shell}
    {flow}
    {wb}
    locale={wb.locale}
    {theme}
    {interactive}
    bind:overlay
    bind:chatOpen
    bind:historyOpen
  >
    {#snippet stepContent()}
      <FlowSteps
        {flow}
        locale={wb.locale}
        showV20Notice={!v20Dismissed && wb.jobs.length > 0 && flow.step === 'packs'}
        onDismissV20={() => (v20Dismissed = true)}
        onInspect={() => (overlay = 'detail')}
        onOpenReview={() => (overlay = 'review')}
        onOpenExport={() => (exportOpen = true)}
        onToast={(msg) => shell?.showToast(msg)}
      />
    {/snippet}

    {#snippet overlayContent(active)}
      {#if active === 'settings'}
        <SettingsSurface
          {wb}
          {theme}
          onOpenExport={() => (exportOpen = true)}
          onOpenPictures={() => (showPictures = true)}
          onOpenToolbox={() => (showToolbox = true)}
          onOpenSetup={() => { overlay = 'none'; flow.go('connect'); }}
        />
      {:else if active === 'review'}
        {#if reviewJob}
          <Review {wb} job={reviewJob} onOpenPictures={() => (showPictures = true)} />
        {:else}
          <div class="plate plate-pad"><p class="fact-line">{wb.text.noJob}</p></div>
        {/if}
      {:else if active === 'detail'}
        <WorkDetailView {flow} {wb} locale={wb.locale} onToast={(msg) => shell?.showToast(msg)} />
      {/if}
    {/snippet}

    {#snippet drawerContent(which)}
      {#if which === 'chat'}
        <ChatDrawer {flow} {wb} locale={wb.locale} onClose={() => (chatOpen = false)} />
      {:else}
        <HistoryDrawer {flow} locale={wb.locale} onClose={() => (historyOpen = false)} onRequestDelete={(job) => (deleteTarget = job)} />
      {/if}
    {/snippet}

    {#snippet modalContent()}
      {#if deleteTarget}
        <DeleteJobModal job={deleteTarget} locale={wb.locale} busy={wb.deleting}
          onConfirm={() => void confirmDelete()} onCancel={() => (deleteTarget = null)} />
      {/if}
      {#if exportOpen}
        <ManualExportModal {wb} locale={wb.locale} sampleJob={flow.done?.job ?? null}
          onClose={() => (exportOpen = false)} onExportSample={() => shell?.showToast(wb.text.saved)} />
      {/if}
      {#if showPictures}
        <PictureReview {wb} close={() => (showPictures = false)} />
      {/if}
      {#if showToolbox}
        <Toolbox {wb} close={() => (showToolbox = false)} />
      {/if}
    {/snippet}
  </AppShell>
{:else}
  <main class="stage-wrap is-centered standalone">
    {#if wb.connection === 'loading'}
      <p class="fact-line" role="status">{wb.text.loading}</p>
    {:else}
      <div class="plate plate-pad stack">
        <div class="actions">
          <Unplug size={20} strokeWidth={1.6} class="warning-text" />
          <h1 class="section-title">{wb.text.offline}</h1>
        </div>
        {#if wb.bootProblem}
          <details class="detail-text">
            <summary>{wb.text.raw}</summary>
            <pre class="raw-error mono">{wb.bootProblem}</pre>
          </details>
        {/if}
        {#if wb.connection === 'offline'}
          <p class="fact-line">{wb.text.browserOnly}</p>
        {:else}
          <div><button type="button" class="btn btn-primary" onclick={() => wb.initialize()}>{wb.text.retry}</button></div>
        {/if}
      </div>
    {/if}
    {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
  </main>
{/if}

<style>
  .standalone { max-width: 680px; }
</style>
