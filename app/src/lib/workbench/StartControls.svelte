<script lang="ts">
  import { ArrowRight } from '@lucide/svelte';
  import type { Job } from './ipc';
  import { chatgptProvider } from './providers';
  import { estimate, type WorkbenchState } from './state.svelte';
  import { settingsCopy } from './settingsCopy';

  let { wb, job = null }: { wb: WorkbenchState; job?: Job | null } = $props();
  let model = $derived(job ? job.model : wb.settings?.translate_model);
  let effort = $derived(job ? job.reasoning_effort : model && wb.settings?.model_efforts[model]);
  let cost = $derived(job || effort ? null : estimate(wb.checked));
  let subject = $derived(job?.id ?? wb.checked);
  let quota = $derived(model?.startsWith(`${chatgptProvider}/`) || model?.startsWith('openai-codex/'));
  let hasDestination = $derived(Boolean(wb.webOrigin && !(job ? job.is_example || job.is_mock : wb.example)));
  let canPublish = $derived(hasDestination && Boolean(wb.settings?.auto_upload) && (!job || job.auto_publish));
  let ready = $derived(Boolean(wb.connection === 'connected' && !wb.savingSettings && !wb.live && model && (job ? wb.canResume(job) :
    wb.checked && wb.checked.entries > wb.checked.existing && !wb.attaching && !wb.scanning)));

  function submit(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    if (!ready) return;
    const checkbox = event.currentTarget.elements.namedItem('publish');
    void wb.runTranslation(job?.id ?? null, canPublish && checkbox instanceof HTMLInputElement && checkbox.checked);
  }
</script>

{#key subject}
  <form class="record-card stack" tabindex="-1" data-translation-setup aria-label={job ? wb.text.resume : wb.text.start} onsubmit={submit}>
    <p class="factline min-w-0">
      {#if job}<span>{wb.languagePair(job)}</span>{/if}
      {#if model}
        <strong class="mono break-all">{model}</strong>
        {#if effort}<span>{settingsCopy[wb.locale].effort} · {settingsCopy[wb.locale][effort]}</span>{/if}
        {#if quota}<span>{wb.text.planQuota}</span>
        {:else if cost}<span>{wb.text.estimate} <strong>{wb.money(cost.low)}{#if cost.high !== cost.low}–{wb.money(cost.high)}{/if}</strong></span>
        {:else}<span>{wb.text.noEstimate}</span>{/if}
      {:else}<span>{wb.text.noModel}</span>{/if}
    </p>
    <div class="actions justify-end">
      {#if hasDestination && model}
        <label class="check-label mr-auto text-sm">
          <input type="checkbox" name="publish" checked={canPublish} disabled={!ready || !canPublish} autocomplete="off" />
          <span title={wb.webOrigin ?? undefined}>{job && !job.auto_publish ? wb.text.jobPrivate : wb.text.publishAfter.replace('{site}', wb.webOrigin?.replace(/^https?:\/\//, '') ?? '')}
            {#if canPublish}<small class="block subtle">{wb.account?.name ?? wb.text.anonymous}</small>{/if}</span>
        </label>
      {/if}
      {#if model}
        <button class="control primary" type="submit" disabled={!ready}>{job ? wb.text.resume : wb.text.start}<ArrowRight size={15} strokeWidth={1.5} /></button>
      {:else}
        <button class="control primary" type="button" onclick={() => wb.open('models')}>{wb.text.models}</button>
      {/if}
    </div>
  </form>
{/key}
