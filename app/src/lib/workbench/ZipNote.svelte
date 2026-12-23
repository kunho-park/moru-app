<script lang="ts">
  import { Info } from '@lucide/svelte';
  import { flowCopy, fmt } from './flowCopy';
  import type { Locale } from './ipc';

  /** An exported pack names its mods and leaves them to the launcher. */
  let { missing, locale }: { missing: number; locale: Locale } = $props();
  let t = $derived(flowCopy(locale));
</script>

<div class="notice-box is-info">
  <Info size={18} class="info-ic" aria-hidden="true" />
  <div class="notice-box-body">
    <strong class="notice-box-title">{fmt(t.zipMissingMods, { n: new Intl.NumberFormat(locale).format(missing) })}</strong>
    <span class="notice-box-sub">{t.zipInstalled}</span>
  </div>
</div>

<style>
  .notice-box :global(.info-ic) { color: var(--info); flex: none; margin-top: 2px; }
</style>
