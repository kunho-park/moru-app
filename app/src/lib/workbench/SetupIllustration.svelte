<script lang="ts">
  import AnvilMark from './AnvilMark.svelte';

  let { animate }: { animate: boolean } = $props();
  const pegboard = $props.id();
</script>

<div class={['scene', { intro: animate }]} aria-hidden="true">
  <svg viewBox="0 0 480 364" fill="none" focusable="false">
    <defs>
      <pattern id={pegboard} width="16" height="16" patternUnits="userSpaceOnUse">
        <circle cx="8" cy="8" r="1.15" fill="var(--line)" />
      </pattern>
    </defs>

    <!-- Pegboard, trim and two fasteners. -->
    <rect x="22" y="22" width="436" height="320" rx="3" fill="var(--bg)" stroke="var(--line)" />
    <rect x="30" y="45" width="420" height="220" fill={`url(#${pegboard})`} />
    <path d="M22 42H458M22 322H458M38 22V42M442 22V42" stroke="var(--line)" />
    <path d="M29 32h5m413 0h5M51 32h39m6 0h7m274 0h7m6 0h39" stroke="var(--line-strong)" />
    <path d="M34 335h6m0-6v6m400 0h6m-6-6v6" stroke="var(--line-strong)" />

    <!-- A pegged copper hammer and a short shop ruler. -->
    <path d="M87 90v-7a5 5 0 0 1 10 0v7" stroke="var(--fg-faint)" />
    <path d="M87 102h11v73l-3 4h-5l-3-4Z" fill="var(--cream-soft)" stroke="var(--line-strong)" />
    <path d="M72 91h28l5-5h13v22h-13l-5-5H72Z" fill="var(--surface-3)" stroke="var(--fg-faint)" />
    <path d="M76 94h25l5-5h9M91 161h7m-7 4h7m-7 4h7" stroke="var(--tone-1)" />
    <path d="M51 130h13v65H51Z" fill="var(--surface)" stroke="var(--line-strong)" />
    <path d="M52 141h6m-6 6h4m-4 6h6m-6 6h4m-4 6h6m-6 6h4m-4 6h6m-6 6h4" stroke="var(--fg-faint)" />

    <!-- Clipped source and translation slips. -->
    <path d="M361 88h64l-9 91h-64Z" fill="var(--surface)" stroke="var(--fg-faint)" />
    <path d="M341 73h44l13 13v75h-57Z" fill="var(--cream-soft)" stroke="var(--fg-faint)" />
    <path d="M385 73v13h13M364 73v-6h9v6" stroke="var(--fg-faint)" />
    <path d="M349 110h39m-39 7h29m-29 7h34m-34 7h20m-20 13h16" stroke="var(--fg-muted)" stroke-opacity=".6" />
    <path d="M399 134h14m-14 7h12m-12 7h7" stroke="var(--tone-2)" />
    <g class="slip-label">
      <text x="349" y="100">en_us</text>
      <text x="369" y="174">ko_kr</text>
    </g>

    <!-- One joinery bench, with its working surface and inset drawer. -->
    <path d="M79 258l39-34h244l39 34Z" fill="var(--surface-3)" stroke="var(--line-strong)" />
    <path d="M88 289h16v18H88zm288 0h16v18h-16z" fill="var(--bg-deep)" stroke="var(--line-strong)" />
    <path d="M79 258h322v34H79Z" fill="var(--surface)" stroke="var(--line-strong)" />
    <path d="M79 265h322M111 292v-27m258 27v-27M96 280h7m274 0h7" stroke="var(--line-strong)" />
    <rect x="182" y="271" width="116" height="15" rx="2" fill="var(--bg)" stroke="var(--line-strong)" />
    <path d="M228 277v3h24v-3" stroke="var(--cream)" stroke-linecap="round" />
    <path d="M123 249h46m-23-7h26m143 7h49m-45-7h33M126 304h228" stroke="var(--line-strong)" />

    <g class="anvil">
      <AnvilMark x="168" y="113" width="160" height="120" style="color: var(--fg-faint)" />
      <path d="M149 130l19-17h160l-19 17Z" fill="var(--cream-strong)" />
      <path d="M309 130l19-17v27l-13 15-19 17 13-15Zm-29 83 19-17v37l-19 17Z" fill="var(--fg-subtle)" />
      <AnvilMark x="149" y="130" width="160" height="120" style="color: var(--cream)" />
      <path d="M150 132h158M178 248h101" stroke="var(--cream-strong)" />
      <path d="M177 143h38m4 0h7m14 0h52M189 226h92" stroke="var(--on-cream)" stroke-opacity=".28" />
      <path d="M185 234h15m-15 5h9m72-5h7" stroke="var(--on-cream)" stroke-opacity=".52" />
    </g>

    <!-- Aligning cuts on the face of the bench, not interactive indicators. -->
    <path d="M41 316h70m258 0h70M56 312v8m368-8v8" stroke="var(--line-strong)" />
    <path d="M234 332h12m-6-4v8" stroke="var(--tone-1)" />
  </svg>
</div>

<style>
  .scene {
    overflow: hidden;
    border: 1px solid var(--line);
    border-radius: var(--radius-card);
    background: var(--bg-deep);
  }
  svg { display: block; inline-size: 100%; block-size: auto; }
  .slip-label { fill: var(--fg-2); font: 9px var(--font-mono); }

  /* The controls are already live. Only the decorative anvil settles, once. */
  @media (prefers-reduced-motion: no-preference) {
    .intro .anvil { animation: settle 280ms var(--ease-out); }
    :global([inert]) .intro .anvil { animation: none; }
    @keyframes settle {
      from { transform: translateY(-14px); opacity: .75; }
      to { transform: translateY(0); opacity: 1; }
    }
  }
</style>
