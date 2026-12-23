<script lang="ts">
  import { ChevronDown } from '@lucide/svelte';

  let { detail, label }: { detail: string; label: string } = $props();
</script>

{#if detail}
  <details class="raw-disclosure">
    <summary><ChevronDown size={15} strokeWidth={1.7} aria-hidden="true" />{label}</summary>
    <pre class="raw-pre">{detail}</pre>
  </details>
{/if}

<style>
  .raw-disclosure { margin-top: 2px; }
  summary {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 40px;
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    cursor: pointer;
    list-style: none;
    white-space: nowrap;
  }
  summary::-webkit-details-marker { display: none; }
  summary:hover { color: var(--fg); }
  .raw-disclosure:not([open]) summary :global(svg) { transform: rotate(-90deg); }
  .raw-pre {
    margin: 4px 0 0;
    padding: 12px 14px;
    border-radius: var(--radius-card);
    background: var(--bg-deep);
    border: 1px solid var(--line-soft);
    font-family: var(--font-mono);
    font-size: var(--fs-xs);
    color: var(--fg-muted);
    overflow-x: auto;
    white-space: pre-wrap;
    word-break: break-all;
  }
</style>
