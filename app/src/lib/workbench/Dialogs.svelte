<script lang="ts">
  import ExportPanel from './ExportPanel.svelte';
  import type { Key } from './copy';
  import DiscordAccount from './DiscordAccount.svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import PublicationPanel from './PublicationPanel.svelte';
  import Notice from './Notice.svelte';
  import Preferences from './Preferences.svelte';
  import PictureReview from './PictureReview.svelte';
  import Toolbox from './Toolbox.svelte';
  import WorldCopy from './WorldCopy.svelte';
  import { jobName, type DialogRequest, type WindowName, type WorkbenchState } from './state.svelte';
  import Window from './Window.svelte';

  let { wb, request }: { wb: WorkbenchState; request: DialogRequest } = $props();
  const titles: Record<WindowName, Key> = {
    settings: 'settings', models: 'models', account: 'account', export: 'export', publish: 'publish',
    pictures: 'pictures', world: 'world',
    toolbox: 'toolbox',
    folder: 'installedPacks', pause: 'pause', cancel: 'cancelJob', chat: 'chat',
  };
  let busy = $state(false);
  let job = $derived(wb.jobs.find(({ id }) => id === request.id) ?? null);

  function close() { if (!busy) wb.close(); }

</script>

{#if request.kind === 'toolbox'}
  <Toolbox {wb} {close} />
{:else if request.kind === 'pictures'}
  <PictureReview {wb} {close} />
{:else if request.kind === 'world'}
  <WorldCopy {wb} {close} />
{:else}
<Window title={wb.text[titles[request.kind]]} subtitle={job ? jobName(job) : undefined} closeLabel={wb.text.close}
  {close} locked={busy} width={request.kind === 'models' ? 710 : request.kind === 'export' ? 600 : 560}>
  <div class="stack">
    {#if request.kind === 'settings' || request.kind === 'models'}
      {#if wb.settings}<Preferences {wb} settings={wb.settings} mode={request.kind} />{/if}
      {#if request.kind === 'settings'}
        <div><button type="button" class="control quiet" onclick={() => wb.reopenSetup()} disabled={Boolean(wb.live) || wb.attaching || wb.scanning}>{wb.text.reopenSetup}</button></div>
      {/if}
    {:else if request.kind === 'folder'}
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} />{/if}
      <LauncherPicker {wb} query={request.text} onSelect={() => wb.finishPackPick(request)} />
    {:else if request.kind === 'pause' || request.kind === 'cancel'}
      {#if request.run && request.run === wb.live && request.run.canInterrupt && (request.kind === 'cancel' ? request.run.signal !== 'cancel' : !request.run.signal)}
        {@const mode = request.kind}
        <p>{mode === 'cancel' ? wb.text.cancelJobNotice : wb.text.pausing}</p>
        {@render confirm(wb.text[titles[mode]], () => { wb.close(); return wb.signal(wb.liveId, mode); })}
      {:else}
        <p class="factline">{job ? wb.text[wb.jobStatus(job)] : wb.text.noJob}</p>
      {/if}
    {:else if request.kind === 'chat'}
      {#if request.text && wb.settings?.lead_model}
        {@const message = request.text}
        <p class="mono">{wb.settings.lead_model}</p>
        <p>{wb.text.chatPrivacy} {wb.text.spendNotice}</p>
        <p class="record-card whitespace-pre-wrap">{message}</p>
        {@render confirm(wb.text.send, () => wb.sendChat(message))}
      {/if}
    {:else if request.kind === 'account'}
      <DiscordAccount {wb} onConnected={close} />
    {:else if request.kind === 'export'}
      {#key request.id}<ExportPanel {wb} {job} {close} bind:busy />{/key}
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

