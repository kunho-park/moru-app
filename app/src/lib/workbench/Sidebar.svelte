<script lang="ts">
  import { Cpu, Plus, Search, SlidersHorizontal, User } from '@lucide/svelte';

  // Jobs and windows come from the core; until it is connected the list is empty and the entries are off.
  const entries = [
    { label: '계정', icon: User, key: '' },
    { label: '모델', icon: Cpu, key: 'Ctrl+M' },
    { label: '설정', icon: SlidersHorizontal, key: 'Ctrl+,' },
  ];
</script>

<nav class="flex min-h-0 flex-col border-r border-line-soft bg-bg-deep" aria-label="작업">
  <div class="flex gap-1.5 px-3 pt-3 pb-1">
    <button
      type="button"
      disabled
      class="inline-flex h-8 flex-1 items-center gap-1.5 rounded-control border border-line px-3 font-semibold text-fg-2"
    >
      <Plus size={16} strokeWidth={1.5} />새 번역
    </button>
    <button type="button" disabled aria-label="작업 검색" class="grid size-8 place-items-center rounded-control text-fg-muted">
      <Search size={16} strokeWidth={1.5} />
    </button>
  </div>
  <h2 class="m-0 px-4 pt-3.5 pb-1.5 text-xs font-normal text-fg-subtle">작업</h2>
  <ul class="m-0 flex list-none flex-col gap-0.5 px-1.5" aria-label="작업 목록"></ul>
  <div class="mt-auto flex flex-col gap-px border-t border-line-soft px-1.5 py-2">
    {#each entries as entry (entry.label)}
      <button type="button" disabled class="flex h-8 items-center gap-2.5 rounded-control px-2.5 text-left text-fg-2">
        <entry.icon size={16} strokeWidth={1.5} />
        <span class="flex-1">{entry.label}</span>
        {#if entry.key}
          <kbd class="rounded-control border border-line px-[5px] font-en text-2xs leading-body text-fg-subtle">{entry.key}</kbd>
        {/if}
      </button>
    {/each}
  </div>
</nav>
