<script lang="ts">
  import { Check, CircleAlert, ExternalLink, Send } from '@lucide/svelte';
  import ArtifactRows from './ArtifactRows.svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import { errorDetail, type Job } from './ipc';
  import { exclusionNote, publicationCopy, publicationStage } from './publication';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb, job, close, busy = $bindable(false) }: {
    wb: WorkbenchState; job: Job | null; close: () => void; busy?: boolean;
  } = $props();
  const text = $derived(publicationCopy(wb.locale));
  const accountBusy = $derived(wb.signingIn || wb.signingOut);
  let attempted = $state(false);
  let failure = $state<string | null>(null);
  let openFailure = $state<string | null>(null);
  let opening = $state(false);
  const result = $derived(job && wb.runs.get(job.id)?.result);
  const exclusions = $derived(exclusionNote(wb.locale, job?.publication, result));
  const uploadError = $derived(attempted ? failure : result?.publication_error);
  const stage = $derived(job ? publicationStage(job, wb.webOrigin, Boolean(uploadError)) : null);
  const manifest = $derived(job?.state === 'completed' ? wb.exportManifest(job.id) : null);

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
    {#if exclusions}<p class="factline">{exclusions}</p>{/if}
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
  <section class="upload-form" aria-label={text.share}>
  <div class="upload-target">
    <span>{wb.text.publishTarget}</span>
    <strong>{jobName(job)}</strong><span>{wb.languagePair(job)}</span>
    <small class="mono">{wb.webOrigin}</small>
  </div>
  {#await manifest}
    <p class="factline" role="status">{text.readingFiles}</p>
  {:then files}
    <ArtifactRows {wb} manifest={files} />
  {:catch error}
    {@render problem(text.noManifest, errorDetail(error))}
  {/await}
  {#if stage === 'failed'}{@render problem(text.failed, uploadError)}{/if}
  <div class="identity">
    <span>{wb.text.publicName}</span><strong><bdi>{wb.account?.name ?? wb.text.anonymous}</bdi></strong>
    <details class="account-option">
      <summary>{text.account}</summary>
      <fieldset disabled={busy}><DiscordAccount {wb} /></fieldset>
    </details>
  </div>
  <div class="consent">
    <p>{text.consent}</p>
    {#if exclusions}<p class="factline">{exclusions}</p>{/if}
  </div>
  <div class="actions justify-end">
    <button type="button" class="control" disabled={busy} onclick={close}>{wb.text.cancel}</button>
    <button type="button" class="control primary" disabled={busy || accountBusy} onclick={submit}>
      <Send size={15} strokeWidth={1.5} aria-hidden="true" />
      <span aria-live="polite">{busy ? text.uploading : stage === 'failed' ? text.retry : text.submit}</span>
    </button>
  </div>
  </section>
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
  .upload-form {display:flex;flex-direction:column;gap:14px;min-height:100%;}
  .upload-form > .actions {margin-top:auto;padding-top:10px;border-top:1px solid var(--line);}
  .upload-target, .identity {display:grid;grid-template-columns:1fr auto;align-items:center;gap:6px 10px;}
  .upload-target > span:first-child, .identity > span, .upload-target small {grid-column:1/-1;color:var(--fg-2);font-size:var(--text-xs);}
  .upload-target strong, .identity strong {overflow-wrap:anywhere;}
  .account-option {grid-column:1/-1;}
  .account-option fieldset {margin-top:8px;}
  .consent {padding-block:10px;border-block:1px solid var(--line);font-size:var(--text-sm);}
  .account-option > summary { cursor: pointer; color: var(--fg-2); }
  .problem { display: flex; gap: 8px; border-color: var(--danger-soft); color: var(--danger); }
</style>
