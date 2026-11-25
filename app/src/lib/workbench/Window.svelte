<script lang="ts">
  import { X } from '@lucide/svelte';
  import type { Snippet } from 'svelte';
  import AnvilMark from './AnvilMark.svelte';

  let { title, subtitle, closeLabel, close, children, width = 560, locked = false }: {
    title: string;
    subtitle?: string;
    closeLabel: string;
    close: () => void;
    children: Snippet;
    width?: number;
    locked?: boolean;
  } = $props();
  const heading = $props.id();

  function show(element: HTMLDialogElement) {
    element.showModal();
    return () => element.close();
  }
</script>

<dialog {@attach show} aria-labelledby={heading} style:max-width={`${width}px`}
  oncancel={(event) => { event.preventDefault(); if (!locked) close(); }}>
  <header>
    <AnvilMark class="h-4 w-5 shrink-0 text-cream" />
    <h2 id={heading}>{title}</h2>
    {#if subtitle}<span class="truncate subtle name-original" title={subtitle}>{subtitle}</span>{/if}
    <button type="button" class="icon-control quiet ml-auto" aria-label={closeLabel} disabled={locked} onclick={close}><X size={16} strokeWidth={1.5} /></button>
  </header>
  <div class="window-content pane-scroll">{@render children()}</div>
</dialog>

<style>
  dialog {
    width: calc(100% - 32px);
    max-height: calc(100vh - 64px);
    margin: auto;
    padding: 0;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-pop);
    background: var(--surface);
    color: var(--fg);
    box-shadow: var(--shadow-pop);
  }
  dialog[open] { display: grid; grid-template-rows: auto minmax(0, 1fr); }
  dialog::backdrop { background: color-mix(in srgb, var(--bg-deep) 68%, transparent); }
  header { display: flex; min-height: 44px; align-items: center; gap: 8px; padding: 4px 8px 4px 16px; border-bottom: 1px solid var(--line); background: var(--bg-deep); }
  h2 { flex: none; margin: 0; font-size: var(--text-sm); font-weight: 650; }
  .window-content { padding: 16px; }
  @media (prefers-reduced-motion: no-preference) and (pointer: fine) {
    dialog[open] { animation: settle var(--dur-fast) var(--ease-out); }
    @keyframes settle { from { opacity: .88; transform: translateY(3px); } }
  }
</style>
