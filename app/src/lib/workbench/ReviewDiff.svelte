<script lang="ts">
  import { changedSpan } from './reviewText';
  let { before, after, beforeLabel, afterLabel, find = '', replacement = '', stacked = false }: {
    before: string | null; after: string; beforeLabel: string; afterLabel: string; find?: string; replacement?: string; stacked?: boolean;
  } = $props();
  let parts = $derived(find && before !== null && before.replaceAll(find, () => replacement) === after ? before.split(find) : null);
  let diff = $derived(parts ? null : changedSpan(before ?? '', after));
</script>
<div class="diff" class:stacked>
  <p class="old"><span class="sr-only">{beforeLabel}: </span>{#if parts}{#each parts as part, i (i)}{#if i}<del>{find}</del>{/if}{part}{/each}{:else if diff}{before === null ? '—' : diff.prefix}<del>{diff.before}</del>{diff.suffix}{/if}</p>
  <p class="new"><span class="sr-only">{afterLabel}: </span>{#if parts}{#each parts as part, i (i)}{#if i}<ins>{replacement}</ins>{/if}{part}{/each}{:else if diff}{diff.prefix}<ins>{diff.after}</ins>{diff.suffix}{/if}</p>
</div>
<style>
  .diff { display: grid; grid-template-columns: repeat(2,minmax(0,1fr)); gap: 6px; }
  .diff.stacked { grid-template-columns: 1fr; gap: 1px; }
  p { padding: 2px 8px; white-space: pre-wrap; overflow-wrap: anywhere; border-radius: var(--radius-control); font-size: var(--text-sm); }
  .old { background: var(--danger-soft); color: var(--fg-2); }
  .new { background: var(--sage-soft); color: var(--fg); }
  del { color: var(--danger); } ins { color: var(--sage-strong); text-decoration: none; font-weight: 600; }
</style>
