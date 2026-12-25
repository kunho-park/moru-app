<script lang="ts">
  import { Unplug } from '@lucide/svelte';
  import AppShell from './AppShell.svelte';
  import ChatDrawer from './ChatDrawer.svelte';
  import DeleteJobModal from './DeleteJobModal.svelte';
  import { untrack } from 'svelte';
  import type { Flow, JobCard } from './flow';
  import { LiveFlow } from './flow.svelte';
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
  /** What 2.1 can do with the jobs of 2.0, told once. */
  const olderJobsKey = 'moru:older-jobs-seen';
  let v20Dismissed = $state(localStorage.getItem(olderJobsKey) === '1');

  const live = untrack(() => new LiveFlow(wb));
  let flow = $derived(providedFlow ?? live);
  $effect(() => { if (!providedFlow && wb.connection === 'connected') untrack(() => live.ready()); });
  // Kept with the settings, so a new computer or a cleared cache opens in the person's own.
  $effect(() => {
    const saved = wb.settings?.theme;
    if (saved) untrack(() => { if (saved !== theme.mode) theme.set(saved); });
  });
  let reviewJob = $derived(wb.job ?? wb.jobs.find((j) => j.state === 'completed') ?? null);

  $effect(() => {
    if (wb.dialog?.kind === 'settings' || wb.dialog?.kind === 'models' || wb.dialog?.kind === 'account') {
      overlay = 'settings';
      wb.close();
    } else if (wb.dialog?.kind === 'export') {
      openExport();
      wb.close();
    } else if (wb.dialog?.kind === 'pictures') {
      showPictures = true;
      wb.close();
    } else if (wb.dialog?.kind === 'toolbox') {
      showToolbox = true;
      wb.close();
    } else if (wb.dialog) {
      // A pack is picked on the first screen; pausing, stopping and sharing are on the job's own.
      const { id } = wb.dialog;
      overlay = 'none';
      if (id) flow.openJob(id); else flow.go('packs');
      wb.close();
    }
  });
  // `/review` and `/logs`, typed or asked for in the chat.
  $effect(() => {
    if (wb.pane !== 'review' && wb.pane !== 'log') return;
    overlay = wb.pane === 'review' ? 'review' : 'detail';
    wb.pane = 'lanes';
  });

  let exportJob = $derived(wb.job?.state === 'completed' ? wb.job : null);
  function openExport() {
    if (wb.job?.state === 'completed') exportOpen = true;
    else wb.notify('noFinishedJob');
  }
  function openJob(id: string) {
    overlay = 'none';
    chatOpen = false;
    historyOpen = false;
    flow.openJob(id);
  }

  async function confirmDelete() {
    if (!deleteTarget) return;
    const id = deleteTarget.id;
    deleteTarget = null;
    await flow.deleteJob(id);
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
        showV20Notice={!v20Dismissed && flow.step === 'packs' && wb.jobs.some(job => job.state === 'completed' && !job.quality && !job.taken)}
        onDismissV20={() => { v20Dismissed = true; localStorage.setItem(olderJobsKey, '1'); }}
        onInspect={() => (overlay = 'detail')}
        onOpenReview={() => (overlay = 'review')}
        onOpenExport={openExport}
        onToast={(msg) => shell?.showToast(msg)}
      />
    {/snippet}

    {#snippet overlayContent(active)}
      {#if active === 'settings'}
        <SettingsSurface
          {wb}
          {theme}
          onOpenExport={openExport}
          onOpenPictures={() => (showPictures = true)}
          onOpenToolbox={() => (showToolbox = true)}
          onOpenSetup={() => { overlay = 'none'; flow.go('connect'); }}
        />
      {:else if active === 'review'}
        {#if reviewJob}
          <Review {wb} job={reviewJob} onOpenPictures={reviewJob.is_map ? undefined : () => (showPictures = true)} />
        {:else}
          <div class="plate plate-pad"><p class="fact-line">{wb.text.noJob}</p></div>
        {/if}
      {:else if active === 'detail'}
        <WorkDetailView {flow} {wb} locale={wb.locale} onToast={(msg) => shell?.showToast(msg)} />
      {/if}
    {/snippet}

    {#snippet drawerContent(which)}
      {#if which === 'chat'}
        <ChatDrawer {flow} {wb} locale={wb.locale} onClose={() => (chatOpen = false)} onOpenJob={openJob} />
      {:else}
        <HistoryDrawer {flow} locale={wb.locale} onClose={() => (historyOpen = false)} onOpenJob={openJob} onRequestDelete={(job) => (deleteTarget = job)} />
      {/if}
    {/snippet}

    {#snippet modalContent()}
      {#if deleteTarget}
        <DeleteJobModal job={deleteTarget} locale={wb.locale} busy={wb.deleting}
          onConfirm={() => void confirmDelete()} onCancel={() => (deleteTarget = null)} />
      {/if}
      {#if exportOpen && exportJob}
        <ManualExportModal {wb} job={exportJob} locale={wb.locale} onClose={() => (exportOpen = false)} />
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
