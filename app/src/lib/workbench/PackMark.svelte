<script lang="ts">
  import AnvilMark from './AnvilMark.svelte';
  let { name = '' }: { name?: string } = $props();
  const tones = ['var(--tone-1)', 'var(--tone-2)', 'var(--tone-3)', 'var(--tone-4)', 'var(--tone-5)'];
  let monogram = $derived((name.match(/[\p{L}\p{N}]+/gu) ?? []).slice(0, 2).map(word => Array.from(word)[0]).join('').toUpperCase());
  let tone = $derived(tones[Array.from(name).reduce((h, ch) => (Math.imul(h, 31) + ch.codePointAt(0)!) >>> 0, 0) % tones.length]);
</script>

<span class="pack-mark" style:--ink={tone} aria-hidden="true">
  {#if monogram}{monogram}{:else}<AnvilMark class="h-4 w-5" />{/if}
</span>

<style>
  .pack-mark {
    display: grid; place-items: center; flex: none; width: var(--mark-size, 34px); aspect-ratio: 1;
    background: color-mix(in srgb, var(--ink) 13%, var(--bg-deep)); border: 1px solid color-mix(in srgb, var(--ink) 32%, var(--line-soft));
    border-radius: var(--radius-control); color: var(--ink); font: 650 var(--text-sm)/1 var(--font-en); letter-spacing: -.03em;
  }
</style>
