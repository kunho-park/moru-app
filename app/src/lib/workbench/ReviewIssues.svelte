<script lang="ts">
  import type { WorkbenchState } from './state.svelte';
  import { reviewCopy } from './reviewCopy';
  import { issueLines } from './reviewText';

  // One row's native messages: localized lines, the raw text only under its own disclosure.
  let { wb, messages, source, tone, fallback }: {
    wb: WorkbenchState; messages: readonly string[]; source: string; tone: 'bad' | 'warn' | null; fallback: string;
  } = $props();
  let lines = $derived(issueLines(messages, reviewCopy(wb.locale), source, fallback));
</script>

<details class={['issues', tone]}>
  <summary>{lines[0]}{lines.length > 1 ? ` · +${wb.number(lines.length - 1)}` : ''}</summary>
  {#each lines.slice(1) as line (line)}<p>{line}</p>{/each}
  <details class="raw"><summary>{wb.text.raw}</summary><pre>{messages.join('\n')}</pre></details>
</details>

<style>
  .issues { min-width: 0; font-size: var(--text-xs); color: var(--fg-muted); }
  .issues.bad { color: var(--danger); }
  .issues.warn { color: var(--warn); }
  summary { display: inline-flex; align-items: center; min-height: 36px; cursor: pointer; overflow-wrap: anywhere; }
  p, .raw { margin-inline-start: 12px; overflow-wrap: anywhere; }
  .raw summary { color: var(--fg-muted); }
  pre { color: var(--fg-2); font: var(--text-xs)/1.5 var(--font-mono); white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
