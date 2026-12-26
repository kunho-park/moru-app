<script lang="ts">
  import type { Flow } from './flow';
  import type { Locale } from './ipc';
  import StepCheck from './StepCheck.svelte';
  import StepConnect from './StepConnect.svelte';
  import StepDone from './StepDone.svelte';
  import StepPacks from './StepPacks.svelte';
  import StepStart from './StepStart.svelte';
  import StepWork from './StepWork.svelte';

  let {
    flow,
    locale,
    showV20Notice = false,
    onDismissV20,
    onInspect,
    onOpenReview,
    onOpenExport,
    onOpenAiSettings,
    onRequestCancel,
    onToast,
  }: {
    flow: Flow;
    locale: Locale;
    showV20Notice?: boolean;
    onDismissV20?: () => void;
    onInspect: () => void;
    onOpenReview: () => void;
    onOpenExport: () => void;
    onOpenAiSettings?: () => void;
    onRequestCancel?: () => void;
    onToast?: (msg: string) => void;
  } = $props();
</script>

{#if flow.step === 'connect'}
  <StepConnect {flow} {locale} {onToast} />
{:else if flow.step === 'packs'}
  <StepPacks {flow} {locale} {showV20Notice} {onDismissV20} />
{:else if flow.step === 'check'}
  <StepCheck {flow} {locale} />
{:else if flow.step === 'start'}
  <StepStart {flow} {locale} {onOpenAiSettings} />
{:else if flow.step === 'work'}
  <StepWork {flow} {locale} {onInspect} {onRequestCancel} />
{:else if flow.step === 'done'}
  <StepDone {flow} {locale} {onOpenReview} {onOpenExport} {onOpenAiSettings} {onToast} />
{/if}
