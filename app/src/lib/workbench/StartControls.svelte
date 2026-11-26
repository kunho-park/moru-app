<script lang="ts">
  import { ArrowRight, Cpu, SlidersHorizontal } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import type { Job } from './ipc';
  import { chatgptProvider, isLocalProvider, modelName, providerName } from './providers';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { estimate, type WorkbenchState } from './state.svelte';
  import { settingsCopy } from './settingsCopy';
  import { tuningFacts } from './translationDefaults';

  let { wb, job = null }: { wb: WorkbenchState; job?: Job | null } = $props();
  let model = $derived(job ? job.model : wb.settings?.translate_model);
  let local = $derived(Boolean(model && isLocalProvider(model.split('/', 1)[0]!)));
  // A local name is its id; only catalog models need their facts.
  const facts = selectedModelFacts(untrack(() => wb.client), () => model && !local ? [model] : []);
  let effort = $derived(job ? job.reasoning_effort : model && wb.settings?.model_efforts[model]);
  // An earlier version's translation keeps lines: the row and the estimate count only the rest.
  let kept = $derived(!job && wb.checked && wb.previous?.scan === wb.checked ? wb.previous.preview : null);
  let cost = $derived(job || effort ? null : estimate(kept ? { ...wb.checked!, ...kept } : wb.checked));
  let subject = $derived(job?.id ?? wb.checked);
  let quota = $derived(model?.startsWith(`${chatgptProvider}/`) || model?.startsWith('openai-codex/'));
  let pending = $derived(!job && wb.checked ? wb.checked.pending : null);
  let hasDestination = $derived(Boolean(wb.webOrigin && !(job ? job.is_example || job.is_mock : wb.example)));
  // A pack known by no name, such as a vanilla game folder, is never published.
  let unnamed = $derived(!job && !wb.selectedInstance?.name);
  let canPublish = $derived(hasDestination && !unnamed && Boolean(wb.settings?.auto_upload) && (!job || job.auto_publish));
  // A paused job keeps the options it started with; only a new one takes today's settings.
  let tuning = $derived(!job && wb.settings ? tuningFacts(wb.settings, wb.locale, value => wb.number(value)) : []);
  let ready = $derived(Boolean(wb.connection === 'connected' && !wb.savingSettings && !wb.live && model && (job ? wb.canResume(job) :
    wb.checked && wb.checked.pending > 0 && !wb.attaching && !wb.scanning)));

  function submit(event: SubmitEvent & { currentTarget: HTMLFormElement }) {
    event.preventDefault();
    if (!ready) return;
    const checkbox = event.currentTarget.elements.namedItem('publish');
    void wb.runTranslation(job?.id ?? null, canPublish && checkbox instanceof HTMLInputElement && checkbox.checked);
  }
</script>

{#key subject}
  <div class="start-dock">
    <form class="start-card" tabindex="-1" data-translation-setup aria-label={job ? wb.text.resume : wb.text.start} onsubmit={submit}>
      <p class="factline start-facts">
        {#if job}<span>{wb.languagePair(job)}</span>{/if}
        {#if model}
          <span class="model" title={model}><Cpu size={13} strokeWidth={1.5} aria-hidden="true" /> <strong>{modelName(model, facts.find(model))}</strong> {providerName(model)}</span>
          {#if effort}<span>{settingsCopy[wb.locale].effort} {settingsCopy[wb.locale][effort]}</span>{/if}
          {#if kept}<span>{wb.text.previousReuse.replace('{n}', wb.number(kept.reused))} · {wb.text.changedLines.replace('{n}', wb.number(kept.translate))}</span>
          {:else if pending != null}<span>{wb.text.pending} {wb.number(pending)}</span>{/if}
          {#if local}<span>{wb.text.localCost}</span>
          {:else if quota}<span>{wb.text.planQuota}</span>
          {:else if cost}<span>{wb.text.estimate} <strong>{wb.money(cost.low)}{#if cost.high !== cost.low}–{wb.money(cost.high)}{/if}</strong></span>
          {:else}<span>{wb.text.noEstimate}</span>{/if}
        {:else}<span>{wb.text.noModel}</span>{/if}
        {#if tuning.length}
          <button type="button" class="tuning" title={settingsCopy[wb.locale].translation} onclick={() => wb.openSettings('translation')}>
            <SlidersHorizontal size={13} strokeWidth={1.5} aria-hidden="true" /><span class="sr-only">{settingsCopy[wb.locale].translation} · </span>{tuning.join(' · ')}
          </button>
        {/if}
      </p>
      <div class="start-actions">
        {#if hasDestination && model}
          <label class="check-label publish">
            <input type="checkbox" name="publish" checked={canPublish} disabled={!ready || !canPublish} autocomplete="off" />
            <span title={wb.webOrigin ?? undefined}>{(job && !job.auto_publish) || unnamed ? wb.text.jobPrivate : wb.text.publishAfter.replace('{site}', wb.webOrigin?.replace(/^https?:\/\//, '') ?? '')}{#if canPublish}<span class="subtle">{` · ${wb.account?.name ?? wb.text.anonymous}`}</span>{/if}</span>
          </label>
        {/if}
        {#if model}
          <button class="control primary start" type="submit" disabled={!ready}>{job ? wb.text.resume : wb.text.start}<ArrowRight size={15} strokeWidth={1.5} aria-hidden="true" /></button>
        {:else}
          <button class="control primary start" type="button" onclick={() => wb.open('models')}>{wb.text.models}</button>
        {/if}
      </div>
    </form>
  </div>
{/key}

<style>
  /* Docked to the conversation's bottom edge so 번역 시작 stays in reach in a small window. */
  .start-dock { position: sticky; bottom: 0; z-index: 2; container-type: inline-size; padding-block: 8px; background: var(--bg); }
  .start-card { display: grid; gap: 8px; padding: 8px 8px 8px 12px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  .start-card:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .start-facts { min-width: 0; }
  .model { min-width: 0; overflow-wrap: anywhere; }
  .model :global(svg) { display: inline; vertical-align: -2px; }
  .tuning { display: inline-flex; align-items: center; gap: 4px; min-width: 0; min-height: 24px; border-radius: var(--radius-control); color: var(--fg-2); text-align: start; overflow-wrap: anywhere; }
  .tuning:hover { color: var(--fg); text-decoration: underline; }
  .tuning:focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .tuning :global(svg) { flex: none; }
  .start-actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: 4px 12px; }
  .publish { align-items: center; min-height: 44px; margin-inline-end: auto; color: var(--fg-2); font-size: var(--text-sm); cursor: pointer; }
  .publish input { margin-top: 0; }
  .start { min-height: 44px; padding-inline: 16px; }
  @container (min-width: 620px) {
    .start-card { grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: 12px; }
  }
</style>
