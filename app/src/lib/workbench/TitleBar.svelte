<script lang="ts">
  import { Minus, Square, X } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';

  // Window buttons call the Tauri window once the shell runs inside it; the browser shell has no window to drive.
  const controls = [
    { label: '최소화', icon: Minus },
    { label: '최대화', icon: Square },
    { label: '닫기', icon: X },
  ];
</script>

<header
  data-titlebar
  data-tauri-drag-region
  class="flex h-9 items-center gap-2.5 border-b border-line-soft bg-bg-deep pl-3.5 text-xs text-fg-muted"
>
  <AnvilMark data-title-mark class="h-4 w-[22px] flex-none text-cream" />
  <b data-title-name class="text-sm font-semibold text-fg">moru</b>
  <div class="ml-auto flex h-full" data-window-controls>
    {#each controls as control (control.label)}
      <button type="button" class="grid h-full w-[46px] place-items-center text-fg-muted" aria-label={control.label} disabled>
        <control.icon size={14} strokeWidth={1.5} />
      </button>
    {/each}
  </div>
</header>
