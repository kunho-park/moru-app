<script lang="ts">
  const tabs = [
    { id: 'lanes', label: '레인' },
    { id: 'review', label: '검수' },
    { id: 'log', label: '로그' },
    { id: 'export', label: '내보내기' },
    { id: 'upload', label: '올리기' },
  ] as const;

  let selected = $state(0);
  const buttons: HTMLButtonElement[] = [];

  function onkeydown(event: KeyboardEvent) {
    const last = tabs.length - 1;
    const next =
      event.key === 'ArrowRight' ? (selected === last ? 0 : selected + 1)
      : event.key === 'ArrowLeft' ? (selected === 0 ? last : selected - 1)
      : event.key === 'Home' ? 0
      : event.key === 'End' ? last
      : null;
    if (next === null) return;
    event.preventDefault();
    selected = next;
    buttons[next]?.focus();
  }
</script>

<aside class="flex min-h-0 min-w-0 flex-col border-l border-line bg-surface" aria-label="작업 패널">
  <div class="flex h-11 flex-none items-stretch gap-0.5 border-b border-line pr-2 pl-3" role="tablist" aria-label="작업 패널">
    {#each tabs as tab, i (tab.id)}
      <button
        bind:this={buttons[i]}
        type="button"
        role="tab"
        id="tab-{tab.id}"
        aria-controls="panel-{tab.id}"
        aria-selected={selected === i}
        tabindex={selected === i ? 0 : -1}
        class="-mb-px flex items-center border-b-2 px-2.5 font-semibold {selected === i
          ? 'border-cream text-fg'
          : 'border-transparent text-fg-muted'}"
        onclick={() => (selected = i)}
        {onkeydown}
      >
        {tab.label}
      </button>
    {/each}
  </div>
  {#each tabs as tab, i (tab.id)}
    <div
      id="panel-{tab.id}"
      role="tabpanel"
      aria-labelledby="tab-{tab.id}"
      hidden={selected !== i}
      class="min-h-0 flex-1 overflow-auto px-4 py-3.5 text-xs text-fg-subtle"
    >
      작업 없음
    </div>
  {/each}
</aside>
