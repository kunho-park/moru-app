<script lang="ts">
  import { FileArchive, Folder, FolderOpen } from '@lucide/svelte';
  import type { Key } from './copy';
  import DiscordAccount from './DiscordAccount.svelte';
  import LauncherPicker from './LauncherPicker.svelte';
  import PublicationPanel from './PublicationPanel.svelte';
  import { basename, errorDetail, type ExportResult } from './ipc';
  import Notice from './Notice.svelte';
  import Preferences from './Preferences.svelte';
  import PictureReview from './PictureReview.svelte';
  import Toolbox from './Toolbox.svelte';
  import WorldCopy from './WorldCopy.svelte';
  import { jobName, languagePair, type DialogRequest, type WindowName, type WorkbenchState } from './state.svelte';
  import Window from './Window.svelte';

  let { wb, request }: { wb: WorkbenchState; request: DialogRequest } = $props();
  const titles: Record<WindowName, Key> = {
    settings: 'settings', models: 'models', account: 'account', export: 'export', publish: 'publish',
    pictures: 'pictures', world: 'world',
    toolbox: 'toolbox',
    folder: 'installedPacks', pause: 'pause', cancel: 'cancelJob', chat: 'chat',
  };
  let busy = $state(false);
  let problem = $state<string | null>(null);
  let exported = $state.raw<ExportResult | null>(null);
  let job = $derived(wb.jobs.find(({ id }) => id === request.id) ?? null);
  let run = $derived(request.id ? wb.runs.get(request.id) : undefined);

  function close() { if (!busy) wb.close(); }

  async function perform(action: () => Promise<unknown>) {
    if (busy) return;
    busy = true;
    problem = null;
    try { await action(); }
    catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }

  async function exportFiles(id: string) {
    const result = await wb.client.call('export_job', { id });
    if (result) exported = result;
  }
</script>

{#if request.kind === 'toolbox'}
  <Toolbox {wb} {close} />
{:else if request.kind === 'pictures'}
  <PictureReview {wb} {close} />
{:else if request.kind === 'world'}
  <WorldCopy {wb} {close} />
{:else}
<Window title={wb.text[titles[request.kind]]} subtitle={job ? jobName(job) : undefined} closeLabel={wb.text.close}
  {close} locked={busy} width={request.kind === 'models' ? 710 : 560}>
  <div class="stack">
    {#if problem}<Notice text={wb.text} notice={{ title: 'error', detail: problem }} />{/if}
    {#if request.kind === 'settings' || request.kind === 'models'}
      {#if wb.settings}<Preferences {wb} settings={wb.settings} mode={request.kind} />{/if}
      {#if request.kind === 'settings'}
        <div><button type="button" class="control quiet" onclick={() => wb.reopenSetup()} disabled={Boolean(wb.live) || wb.attaching || wb.scanning}>{wb.text.reopenSetup}</button></div>
      {/if}
    {:else if request.kind === 'folder'}
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} />{/if}
      <LauncherPicker {wb} query={request.text} onSelect={() => wb.finishPackPick(request)} />
    {:else if request.kind === 'pause' || request.kind === 'cancel'}
      {#if job && wb.liveId === job.id && !wb.live?.signal}
        {@const mode = request.kind}
        <p>{mode === 'cancel' ? wb.text.cancelJobNotice : wb.text.pausing}</p>
        {@render confirm(wb.text[titles[mode]], () => { wb.close(); return wb.signal(job.id, mode); })}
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
      {#if !job}<p class="factline">{wb.text.noJob}</p>
      {:else if job.state !== 'completed'}<p class="factline">{wb.text.completedOnly}</p>
      {:else}
        <div class="factline"><strong>{languagePair(job)}</strong>{#if job.is_example}<span class="badge">{wb.text.example}</span>{/if}</div>
        {#if exported}
          {#if exported.files.length}{@render fileList(wb.text.exportFiles, exported.files)}
          {:else}<p class="factline" role="status">{wb.text.exportNoFiles}</p>{/if}
        {:else if run?.result?.export?.files.length}
          {@render fileList(wb.text.generated, run.result.export.files)}
        {:else if run?.result?.export_error}
          <Notice text={wb.text} notice={{ title: 'error', detail: run.result.export_error }} />
        {/if}
        <div class="record-card flex items-center gap-2"><Folder class="text-cream" size={16} strokeWidth={1.5} />{wb.text.exportLocation}</div>
        <div class="actions justify-end">
          <button type="button" class="control" disabled={busy} onclick={close}>{wb.text.close}</button>
          <button type="button" class="control primary" disabled={busy} onclick={() => perform(() => exportFiles(job.id))}>
            <FolderOpen size={16} strokeWidth={1.5} />{busy ? wb.text.exporting : wb.text.exportChoose}
          </button>
        </div>
      {/if}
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

{#snippet fileList(title: string, files: string[])}
  <section class="record-card stack" aria-label={title}>
    <h3 class="font-semibold">{title} · {wb.number(files.length)}</h3>
    <ul>
      {#each files as path (path)}
        <li class="flex gap-2 border-t border-line py-2">
          <FileArchive class="shrink-0 text-cream" size={16} strokeWidth={1.5} />
          <div class="min-w-0"><strong class="name-original">{basename(path)}</strong><p class="mono text-xs subtle">{path}</p></div>
        </li>
      {/each}
    </ul>
  </section>
{/snippet}
