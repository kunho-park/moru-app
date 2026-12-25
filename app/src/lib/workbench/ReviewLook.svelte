<script lang="ts">
  import GameLookCard from './GameLookCard.svelte';
  import type { Locale } from './ipc';
  import PictureLook from './PictureLook.svelte';
  import type { RowLook } from './reviewLook';

  let {
    look,
    locale,
    maxHeight = 420,
    compact = false,
    deskBusy = false,
    showLeftSummary = true,
    activeRow = null,
    showOverflowBanner = true,
  }: {
    look: RowLook;
    locale: Locale;
    maxHeight?: number;
    compact?: boolean;
    deskBusy?: boolean;
    showLeftSummary?: boolean;
    activeRow?: number | null;
    showOverflowBanner?: boolean;
  } = $props();
</script>

<div class="review-look" data-look={look.kind}>
  {#if look.kind === 'picture'}
    <PictureLook
      entry={look.entry}
      {locale}
      label={look.label}
      {maxHeight}
      {compact}
      {deskBusy}
      {showLeftSummary}
      onRetry={look.onRetry}
    />
  {:else if look.kind === 'game'}
    <GameLookCard
      entry={look.entry}
      {locale}
      {maxHeight}
      {compact}
      {deskBusy}
      {activeRow}
      {showOverflowBanner}
      onRetry={look.onRetry}
    />
  {/if}
</div>

<style>
  .review-look { min-width: 0; }
</style>
