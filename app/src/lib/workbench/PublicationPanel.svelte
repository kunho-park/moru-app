<script lang="ts">
  import { Check, CircleAlert, ExternalLink, Send } from '@lucide/svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import { errorDetail, type Job } from './ipc';
  import { publicationCopy, publicationStage } from './publication';
  import type { WorkbenchState } from './state.svelte';

  let { wb, job, close, busy = $bindable(false) }: {
    wb: WorkbenchState; job: Job | null; close: () => void; busy?: boolean;
  } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const accountBusy = $derived(wb.signingIn || wb.signingOut);
  let attempted = $state(false);
  let failure = $state<string | null>(null);
  let openFailure = $state<string | null>(null);
  let opening = $state(false);
  const uploadError = $derived(attempted ? failure : job && wb.runs.get(job.id)?.result?.publication_error);
  const stage = $derived(job ? publicationStage(job, wb.webOrigin, Boolean(uploadError)) : null);

  async function submit() {
    if (!job || busy || accountBusy || (stage !== 'ready' && stage !== 'failed')) return;
    attempted = true;
    failure = null;
    busy = true;
    try { await wb.publish(job); }
    catch (error) { failure = errorDetail(error); }
    finally { busy = false; }
  }

  async function openPublication() {
    if (!job || busy || (!job.publication && (stage !== 'unconfirmed' || !wb.webOrigin))) return;
    openFailure = null;
    opening = true;
    busy = true;
    try { await wb.openPack(job.id); }
    catch (error) { openFailure = errorDetail(error); }
    finally {
      opening = false;
      busy = false;
    }
  }
</script>

{#if !job}
  <p class="factline">{wb.text.noJob}</p>
{:else if stage === 'ineligible'}
  <p class="factline">{wb.text[job.is_example ? 'exampleNotPublic' : job.is_mock ? 'mockNotPublic' : 'completedOnly']}</p>
{:else if job.publication}
  <div class="record-card stack" role="status">
    <p class="flex items-center gap-2 ok-text"><Check size={16} strokeWidth={1.5} aria-hidden="true" /><strong>{text.published}</strong></p>
    <p class="mono">{job.publication.url}</p>
  </div>
  {#if openFailure}{@render problem(wb.text.error, openFailure)}{/if}
  <div class="actions justify-end">
    <button type="button" class="control" disabled={busy} onclick={close}>{wb.text.close}</button>
    <button type="button" class="control primary" disabled={busy} onclick={openPublication}>
      <ExternalLink size={15} strokeWidth={1.5} aria-hidden="true" />
      {opening ? text.opening : text.openPublication}
    </button>
  </div>
{:else if stage === 'unconfirmed'}
  {@render problem(text.unconfirmed, uploadError, text.noRetry)}
  {#if wb.webOrigin}{@render destination()}{/if}
  <div class="actions justify-end">
    <button type="button" class="control" disabled={busy} onclick={close}>{wb.text.close}</button>
    {#if wb.webOrigin}
      <button type="button" class="control primary" disabled={busy} onclick={openPublication}>
        <ExternalLink size={15} strokeWidth={1.5} aria-hidden="true" />
        {opening ? text.opening : text.checkSite}
      </button>
    {/if}
  </div>
  {#if openFailure}{@render problem(wb.text.error, openFailure)}{/if}
{:else if stage === 'unavailable'}
  <p class="factline">{wb.text.webUnavailable}</p>
{:else}
  <div class="record-card stack">
    <p>{text.consent}</p>
    {@render destination()}
    <p class="factline">{wb.text.publicName} <strong><bdi>{wb.account?.name ?? wb.text.anonymous}</bdi></strong></p>
  </div>
  {#if stage === 'failed'}{@render problem(text.failed, uploadError)}{/if}
  <details class="record-card account-option">
    <summary>{text.account}</summary>
    <fieldset class="mt-3" disabled={busy}><DiscordAccount {wb} /></fieldset>
  </details>
  <div class="actions justify-end">
    <button type="button" class="control" disabled={busy} onclick={close}>{wb.text.cancel}</button>
    <button type="button" class="control primary" disabled={busy || accountBusy} onclick={submit}>
      <Send size={15} strokeWidth={1.5} aria-hidden="true" />
      <span aria-live="polite">{busy ? text.uploading : stage === 'failed' ? text.retry : text.submit}</span>
    </button>
  </div>
{/if}

{#snippet destination()}
  <p class="factline">{wb.text.publishTarget} <strong class="mono">{wb.webOrigin}</strong></p>
{/snippet}

{#snippet problem(title: string, details?: string | null, guidance?: string)}
  <div class="record-card problem" role="alert">
    <CircleAlert size={16} strokeWidth={1.5} class="mt-0.5 shrink-0" aria-hidden="true" />
    <div class="min-w-0">
      <strong>{title}</strong>
      {#if guidance}<p class="detail-text mt-1">{guidance}</p>{/if}
      {#if details}
        <details class="detail-text mt-1">
          <summary>{wb.text.raw}</summary>
          <pre class="raw-error mono mt-1">{details}</pre>
        </details>
      {/if}
    </div>
  </div>
{/snippet}

<style>
  .account-option > summary { cursor: pointer; color: var(--fg-2); }
  .problem { display: flex; gap: 8px; border-color: var(--danger-soft); color: var(--danger); }
</style>
