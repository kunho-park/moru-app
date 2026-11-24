<script lang="ts">
  import { onMount } from 'svelte';
  import type { Exit, Launch } from '../launch/launch';
  import { createIntroMotion } from './introMotion';

  interface Props {
    launch: Launch;
    /** Called at the intro's first frame; the exit waits for it. */
    ready: () => Promise<void>;
    version: string;
    ondone: () => void;
  }

  let { launch, ready, version, ondone }: Props = $props();

  let root: HTMLElement;
  let backdrop: HTMLElement;
  let slot: HTMLElement;
  let bench: HTMLElement;
  let streak: HTMLElement;
  let ring: HTMLElement;
  let flash: HTMLElement;
  let word = $state<HTMLElement | null>(null);
  let ver = $state<HTMLElement | null>(null);
  let canvas: HTMLCanvasElement;
  let flyer: HTMLElement;
  let flyerY: HTMLElement;
  let anvil: SVGSVGElement;
  let glow: SVGPathElement;

  onMount(() => {
    const motion = createIntroMotion(
      {
        root, backdrop, slot, bench, streak, ring, flash, word, ver, canvas, flyer, flyerY, anvil, glow,
        titlebar: document.querySelector<HTMLElement>('[data-titlebar]'),
      },
      launch.mode,
      launch.reduced,
    );
    launch.start(ready());
    motion.seek(0);
    // marks show up in the DevTools performance panel and let scripts time a launch
    performance.mark('moru:intro-start', { detail: { mode: launch.mode, reduced: launch.reduced } });

    let built: Exit | null = null;
    let raf = 0;
    const frame = () => {
      const state = launch.tick();
      if (state.exit && state.exit !== built) {
        built = state.exit;
        motion.exit(state.exit);
      }
      motion.seek(launch.timeline());
      if (launch.phase() === 'done') {
        performance.measure('moru:intro', { start: 'moru:intro-start', detail: { ...state, mode: launch.mode } });
        return ondone();
      }
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);

    // any key or press skips, except on the title bar: people drag or close the window there
    const onkey = () => launch.skip();
    const onpointer = (event: PointerEvent) => {
      if (!(event.target instanceof Element && event.target.closest('[data-titlebar]'))) launch.skip();
    };
    addEventListener('keydown', onkey, { capture: true });
    addEventListener('pointerdown', onpointer, { capture: true });

    return () => {
      cancelAnimationFrame(raf);
      removeEventListener('keydown', onkey, { capture: true });
      removeEventListener('pointerdown', onpointer, { capture: true });
      motion.destroy();
    };
  });
</script>

<div class="intro" bind:this={root} role="status">
  <span class="sr">moru 시작 중</span>
  <div class="backdrop" bind:this={backdrop} aria-hidden="true">
    <div class="group">
      <div class="slot" bind:this={slot}>
        <i class="fx streak" bind:this={streak}></i>
        <i class="fx ring" bind:this={ring}></i>
        <i class="fx flash" bind:this={flash}></i>
      </div>
      <div class="bench"><i bind:this={bench}></i></div>
      {#if launch.mode === 'first'}
        <div class="word" bind:this={word}><span>m</span><span>o</span><span>r</span><span>u</span></div>
        <p class="ver" bind:this={ver}>v{version}</p>
      {/if}
    </div>
  </div>
  <!-- under the mark, so sparks look like they fly off the far side of the face -->
  <canvas class="sparks" bind:this={canvas} aria-hidden="true"></canvas>
  <div class="flyer" bind:this={flyer} aria-hidden="true">
    <div class="flyer-y" bind:this={flyerY}>
      <svg class="anvil" bind:this={anvil} viewBox="0 0 32 24">
        <path
          class="body"
          d="M0 0H32V5.4L29.4 8.4H21.2C21.2 11.6 22.4 14.6 25.4 16.6H26.2V24H5.8V16.6H6.6C9.6 14.6 10.8 11.6 10.8 8.4H2.6L0 5.4Z"
        />
        <path
          class="glow"
          bind:this={glow}
          d="M0 0H32V5.4L29.4 8.4H21.2C21.2 11.6 22.4 14.6 25.4 16.6H26.2V24H5.8V16.6H6.6C9.6 14.6 10.8 11.6 10.8 8.4H2.6L0 5.4Z"
        />
      </svg>
    </div>
  </div>
</div>

<style>
  /* stops at the title bar so the window can still be moved and closed during the intro */
  .intro {
    position: fixed;
    inset: 0;
    z-index: 10;
    pointer-events: none;
  }
  .backdrop {
    position: absolute;
    inset: 0;
    display: grid;
    place-items: center;
    background: var(--bg);
    pointer-events: auto;
  }
  .group {
    display: flex;
    flex-direction: column;
    align-items: center;
    transform: translateY(-8px);
  }
  /* the slot only reserves space; the mark flies from outside the backdrop so the backdrop can fade without it */
  .slot {
    position: relative;
    width: 136px;
    height: 102px;
  }
  .bench {
    position: relative;
    width: 360px;
    height: 1px;
  }
  .bench i {
    position: absolute;
    inset: 0;
    background: var(--line);
  }
  /* clip only the bottom edge so the letters rise out from under the bench line */
  .word {
    margin-top: 18px;
    display: flex;
    font-family: var(--font-en);
    font-size: 88px;
    font-weight: 720;
    line-height: 0.92;
    letter-spacing: -0.045em;
    color: var(--fg);
    clip-path: inset(-18px -48px 0 -48px);
  }
  .word span {
    display: block;
  }
  .ver {
    margin: 26px 0 0;
    font-family: var(--font-mono);
    font-size: var(--text-xs);
    line-height: var(--leading-ui);
    letter-spacing: 0.04em;
    color: var(--fg-subtle);
    font-variant-numeric: tabular-nums;
  }
  /* anchored at the anvil face */
  .fx {
    position: absolute;
    left: 50%;
    top: 0;
    pointer-events: none;
  }
  .ring {
    width: 300px;
    height: 76px;
    margin: -38px 0 0 -150px;
    border: 1.5px solid var(--cream);
    border-radius: 50%;
    opacity: 0;
  }
  .flash {
    width: 220px;
    height: 2px;
    margin: -1px 0 0 -110px;
    border-radius: 2px;
    background: var(--cream-strong);
    opacity: 0;
  }
  .streak {
    width: 2px;
    height: 120px;
    margin: -120px 0 0 -1px;
    border-radius: 2px;
    background: var(--cream-strong);
    opacity: 0;
    transform-origin: 50% 100%;
  }
  .flyer,
  .flyer-y {
    position: absolute;
    left: 0;
    top: 0;
    transform-origin: 0 0;
  }
  .anvil {
    display: block;
    width: 136px;
    height: 102px;
    transform-origin: 50% 100%;
    overflow: visible;
  }
  .anvil .body {
    fill: var(--cream);
  }
  .anvil .glow {
    fill: var(--cream-strong);
    opacity: 0;
  }
  .sparks {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
</style>
