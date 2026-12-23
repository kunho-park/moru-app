<script lang="ts">
  import ExportPanel from './ExportPanel.svelte';
  import type { Key } from './copy';
  import LauncherPicker from './LauncherPicker.svelte';
  import MapExport from './MapExport.svelte';
  import MapPicker from './MapPicker.svelte';
  import PublicationPanel from './PublicationPanel.svelte';
  import Notice from './Notice.svelte';
  import PictureReview from './PictureReview.svelte';
  import Toolbox from './Toolbox.svelte';
  import { jobName, type DialogRequest, type WindowName, type WorkbenchState } from './state.svelte';
  import Window from './Window.svelte';

  let { wb, request }: { wb: WorkbenchState; request: DialogRequest } = $props();
  const titles: Record<WindowName, Key> = {
    settings: 'settings', models: 'models', account: 'account', export: 'export', publish: 'publish',
    pictures: 'pictures', map: 'map',
    toolbox: 'toolbox',
    folder: 'installedPacks', pause: 'pause', cancel: 'cancelJob',
  };
  let busy = $state(false);
  let job = $derived(wb.jobs.find(({ id }) => id === request.id) ?? null);

  function close() { if (!busy) wb.close(); }

</script>

{#if request.kind === 'toolbox'}
  <Toolbox {wb} {close} />
{:else if request.kind === 'pictures'}
  <PictureReview {wb} {close} />
{:else}
<Window title={wb.text[titles[request.kind]]} subtitle={job ? jobName(job) : undefined} closeLabel={wb.text.close}
  {close} locked={busy} width={request.kind === 'export' ? 600 : 560}>
  <div class="stack">
    {#if request.kind === 'folder'}
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} />{/if}
      <LauncherPicker {wb} query={request.text} onSelect={() => wb.finishPackPick(request)} />
    {:else if request.kind === 'map'}
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} />{/if}
      <MapPicker {wb} />
    {:else if request.kind === 'pause' || request.kind === 'cancel'}
      {#if request.run && request.run === wb.live && request.run.canInterrupt && (request.kind === 'cancel' ? request.run.signal !== 'cancel' : !request.run.signal)}
        {@const mode = request.kind}
        {@const run = request.run}
        {#if run.total != null}<p class="factline">{wb.number(run.done)} / {wb.number(run.total)}</p>{/if}
        {@render confirm(wb.text[titles[mode]], () => {
          if (run !== wb.live) return;
          // Closing clears the request that supplies both the run and the mode.
          void wb.signal(wb.liveId, mode);
          wb.close();
        })}
      {:else}
        <p class="factline">{job ? wb.text[wb.jobStatus(job)] : wb.text.noJob}</p>
      {/if}
    {:else if request.kind === 'export'}
      {#key request.id}{#if job?.is_map}<MapExport {wb} {job} bind:busy />{:else}<ExportPanel {wb} {job} {close} bind:busy />{/if}{/key}
    {:else if request.kind === 'publish'}
      <PublicationPanel {wb} {job} {close} bind:busy />
    {/if}
  </div>
</Window>
{/if}

{#snippet confirm(label: string, action: () => void | Promise<void>)}
  <div class="actions justify-end">
    <button type="button" class="control" onclick={close}>{wb.text.cancel}</button>
    <button type="button" class="control primary" onclick={action}>{label}</button>
  </div>
{/snippet}

