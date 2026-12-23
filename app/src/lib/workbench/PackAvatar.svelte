<script lang="ts">
  import { Map } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';

  let { name = '', icon = null, map = false, size = 'md' }: {
    name?: string;
    icon?: string | null;
    map?: boolean;
    size?: 'sm' | 'md' | 'lg';
  } = $props();

  const tones = ['var(--tone-1)', 'var(--tone-2)', 'var(--tone-3)', 'var(--tone-4)', 'var(--tone-5)'];
  let monogram = $derived((name.match(/[\p{L}\p{N}]+/gu) ?? []).slice(0, 2).map((word) => Array.from(word)[0]).join('').toUpperCase());
  let tone = $derived(tones[Array.from(name).reduce((h, ch) => (Math.imul(h, 31) + ch.codePointAt(0)!) >>> 0, 0) % tones.length]);
</script>

<span class={['pack-avatar', `is-${size}`]} style:--ink={tone} aria-hidden="true">
  {#if icon}
    <img src={icon} alt="" />
  {:else if map}
    <span class="monogram"><Map size={size === 'sm' ? 14 : size === 'lg' ? 24 : 20} strokeWidth={1.6} /></span>
  {:else if monogram}
    <span class="monogram">{monogram}</span>
  {:else}
    <span class="monogram"><AnvilMark class="anvil" /></span>
  {/if}
</span>

<style>
  .pack-avatar {
    width: 48px;
    height: 48px;
    border-radius: var(--radius-card);
    flex: none;
    overflow: hidden;
    display: grid;
    place-items: center;
    background: var(--bg-deep);
    border: 1px solid var(--line);
  }
  .pack-avatar.is-lg { width: 56px; height: 56px; border-radius: var(--radius-row); }
  .pack-avatar.is-sm { width: 24px; height: 24px; border-radius: 5px; }
  img { width: 100%; height: 100%; object-fit: cover; display: block; }
  .monogram {
    width: 100%;
    height: 100%;
    display: grid;
    place-items: center;
    font-family: var(--font-en);
    font-weight: 700;
    font-size: var(--fs-md);
    letter-spacing: -0.03em;
    background: color-mix(in srgb, var(--ink) 16%, var(--bg-deep));
    color: var(--ink);
  }
  .is-sm .monogram { font-size: var(--fs-xs); }
  .monogram :global(.anvil) { width: 20px; height: 15px; }
  .is-sm .monogram :global(.anvil) { width: 13px; height: 10px; }
</style>
