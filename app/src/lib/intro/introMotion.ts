// The launch intro: the anvil drops onto the bench, an unseen hammer strikes it, sparks fly, the wordmark rises, and on exit
// the mark flies into the title bar. Every animation is paused and driven to the launch timeline by `seek`, so holding for a
// slow core and resuming from that frame both come for free. Only transform, opacity, clip-path and one canvas animate.

import { type Exit, type LaunchMode, TIMING } from '../launch/launch';

export interface IntroElements {
  readonly root: HTMLElement;
  readonly backdrop: HTMLElement;
  readonly slot: HTMLElement;
  readonly bench: HTMLElement;
  readonly streak: HTMLElement;
  readonly ring: HTMLElement;
  readonly flash: HTMLElement;
  readonly word: HTMLElement | null;
  readonly ver: HTMLElement | null;
  readonly canvas: HTMLCanvasElement;
  readonly flyer: HTMLElement;
  readonly flyerY: HTMLElement;
  readonly anvil: SVGSVGElement;
  readonly glow: SVGPathElement;
  /** The destination's title bar: its mark (`[data-title-mark]`) is where the flight lands. */
  readonly titlebar: HTMLElement | null;
}

export interface IntroMotion {
  /** Draws the frame at timeline time `t` (ms). */
  seek(t: number): void;
  /** Adds the exit to the timeline; a later skip replaces a running flight. */
  exit(exit: Exit): void;
  destroy(): void;
}

// Gravity for the drop, a strong ease-out for impacts and reveals, ease-in-out for on-screen travel.
const EASE = {
  fall: 'cubic-bezier(0.55, 0, 1, 0.45)',
  out: 'cubic-bezier(0.16, 1, 0.3, 1)', // --ease-out
  std: 'cubic-bezier(0.25, 1, 0.5, 1)', // --ease-standard
  travel: 'cubic-bezier(0.6, 0, 0.2, 1)',
  rise: 'cubic-bezier(0.3, 0, 0.1, 1)',
  fade: 'cubic-bezier(0.4, 0, 0.2, 1)', // cross-fade: both frames share the middle
};

interface Choreography {
  dropFrom: number;
  drop: readonly [number, number];
  land: number;
  streak: readonly [number, number];
  strike: number;
  squash: number;
  bench: number;
  ring: number;
  word: number | null;
  ver: number | null;
  sparks: number;
  embers: number;
}

const CHOREOGRAPHY: Record<LaunchMode, Choreography> = {
  first: {
    dropFrom: -72, drop: [80, 360], land: 360, streak: [548, 600], strike: 600, squash: 420, bench: 420, ring: 540,
    word: 820, ver: 1220, sparks: 108, embers: 26,
  },
  short: {
    dropFrom: -48, drop: [0, 220], land: 220, streak: [244, 280], strike: 280, squash: 320, bench: 300, ring: 380,
    word: null, ver: null, sparks: 84, embers: 16,
  },
};

const SPARK_SEED = 0x6d6f7275; // 'moru'
const SPARK_STEP = 1 / 240;

interface Spark {
  ember: boolean;
  x0: number;
  vx: number;
  vy: number;
  life: number;
  delay: number;
  w: number;
  color: string;
  phase: number;
  g: number;
  drag: number;
}

function mulberry32(seed: number): () => number {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** A deterministic burst: the same sparks every launch, simulated at a fixed step so any timeline time draws exactly.
    `cool` = weighted colours a spark settles into after its white-hot start. */
function makeSparks(c: Choreography, cool: readonly (readonly [string, number])[]): Spark[] {
  const r = mulberry32(SPARK_SEED);
  const pick = () => {
    let n = r() * 100;
    for (const [color, weight] of cool) if ((n -= weight) < 0) return color;
    return cool[0]![0];
  };
  const list: Spark[] = [];
  for (let i = 0; i < c.sparks + c.embers; i++) {
    const ember = i >= c.sparks;
    const side = r() < 0.5 ? -1 : 1;
    const spread = ember ? 10 + r() * 70 : 18 + Math.pow(r(), 0.8) * 64; // degrees from vertical, sideways-biased
    const a = ((-90 + side * spread) * Math.PI) / 180;
    const v = ember ? 90 + r() * 220 : 380 + Math.pow(r(), 1.1) * 980; // px/s: most slower, a few very fast
    list.push({
      ember,
      x0: (r() - 0.5) * 30,
      vx: Math.cos(a) * v,
      vy: Math.sin(a) * v,
      life: ember ? 0.9 + r() * 0.7 : 0.5 + r() * 0.65,
      delay: ember ? 0.03 + r() * 0.08 : Math.pow(r(), 1.6) * 0.09, // a spray, not a pop
      w: ember ? 1.6 + r() * 1.2 : 0.9 + r() * 1.1,
      color: pick(),
      phase: r() * 6.28,
      g: ember ? 820 : 1700,
      drag: ember ? 2.2 : 1.25,
    });
  }
  return list;
}

export function createIntroMotion(els: IntroElements, mode: LaunchMode, reduced: boolean): IntroMotion {
  const c = CHOREOGRAPHY[mode];
  const timing = TIMING[mode];
  const anims: Animation[] = [];
  const titleAnims: Animation[] = [];
  const ctx = els.canvas.getContext('2d');
  const titleMark = els.titlebar?.querySelector<SVGElement>('[data-title-mark]') ?? null;
  const titleName = els.titlebar?.querySelector<HTMLElement>('[data-title-name]') ?? null;
  let slot = els.slot.getBoundingClientRect();
  let origin = { x: 0, y: 0, floor: 0 };
  let lastT = 0;
  let flight = false;

  const anim = (
    el: Element,
    frames: Keyframe[],
    start: number,
    duration: number,
    easing = 'linear',
    fill: FillMode = 'both',
    into = anims,
  ) => {
    const a = el.animate(frames, { delay: start, duration, easing, fill });
    a.pause();
    a.currentTime = lastT;
    into.push(a);
    return a;
  };

  const style = getComputedStyle(document.documentElement);
  const token = (name: string) => style.getPropertyValue(name).trim();
  const hot = token('--cream-strong');
  const sparks = makeSparks(c, [
    [token('--cream'), 40],
    [token('--tone-1'), 24],
    [token('--sage'), 14],
    [hot, 12],
    [token('--tone-2'), 10],
  ]);

  function place() {
    const top = els.titlebar?.getBoundingClientRect().bottom ?? 0;
    els.backdrop.style.top = `${top}px`;
    slot = els.slot.getBoundingClientRect();
    els.flyer.style.left = `${slot.left}px`;
    els.flyer.style.top = `${slot.top}px`;
    origin = { x: slot.left + slot.width / 2, y: slot.top + 3, floor: slot.height - 3 };
    if (!ctx) return;
    const dpr = devicePixelRatio || 1;
    els.canvas.width = innerWidth * dpr;
    els.canvas.height = innerHeight * dpr;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  }

  function drawSparks(t: number) {
    if (!ctx) return;
    ctx.clearRect(0, 0, innerWidth, innerHeight);
    const age0 = (t - c.strike) / 1000;
    if (reduced || age0 < 0) return;
    ctx.lineCap = 'round';
    for (const p of sparks) {
      const age = age0 - p.delay;
      if (age < 0 || age > p.life) continue;
      let x = p.x0;
      let y = 0;
      let vx = p.vx;
      let vy = p.vy;
      for (let n = Math.floor(age / SPARK_STEP); n > 0; n--) {
        const k = 1 - p.drag * SPARK_STEP;
        vx *= k;
        vy = (vy + p.g * SPARK_STEP) * k;
        x += vx * SPARK_STEP;
        y += vy * SPARK_STEP;
        // bounce off the bench line (360 px wide, centred under the anvil)
        if (vy > 0 && y > origin.floor && y - vy * SPARK_STEP <= origin.floor && Math.abs(x) < 180) {
          y = origin.floor;
          vy *= -0.3;
          vx *= 0.6;
        }
      }
      const life = age / p.life;
      ctx.globalAlpha = Math.max(0, Math.pow(1 - life, 1.3) * (0.82 + 0.18 * Math.sin(age * 70 + p.phase)));
      ctx.strokeStyle = life < 0.22 ? hot : p.color;
      ctx.lineWidth = p.w;
      const px = origin.x + x;
      const py = origin.y + y;
      const speed = Math.hypot(vx, vy);
      const len = Math.min(speed * (p.ember ? 0.006 : 0.026), 42) / (speed || 1);
      ctx.beginPath();
      ctx.moveTo(px, py);
      ctx.lineTo(px - vx * len, py - vy * len);
      ctx.stroke();
    }
    ctx.globalAlpha = 1;
  }

  function build() {
    const [d0] = c.drop;
    const s = c.strike;
    const q1 = s + c.squash * 0.22;
    const q2 = s + c.squash * 0.55;
    const q3 = s + c.squash;
    const at = (ms: number) => Math.min(1, Math.max(0, (ms - d0) / (q3 - d0)));
    // one transform track: fall, landing squash, hammer squash
    anim(els.anvil, [
      { offset: 0, transform: `translateY(${c.dropFrom}px) scale(0.97, 1.03)`, opacity: 0, easing: EASE.fall },
      { offset: 0.12, opacity: 1 },
      { offset: at(c.land), transform: 'translateY(0) scale(1, 1)', easing: EASE.out },
      { offset: at(c.land + 60), transform: 'translateY(0) scale(1.035, 0.955)', easing: EASE.std },
      { offset: at(Math.min(c.land + 180, s)), transform: 'translateY(0) scale(1, 1)' },
      { offset: at(s), transform: 'translateY(0) scale(1, 1)', easing: EASE.out },
      { offset: at(q1), transform: 'translateY(0) scale(1.08, 0.86)', easing: EASE.std },
      { offset: at(q2), transform: 'translateY(0) scale(0.97, 1.045)', easing: EASE.std },
      { offset: 1, transform: 'translateY(0) scale(1, 1)', opacity: 1 },
    ], d0, q3 - d0);
    anim(els.bench, [{ transform: 'scaleX(0)', opacity: 0.4 }, { transform: 'scaleX(1)', opacity: 1 }], c.land, c.bench, EASE.out);
    // the hammer itself is never drawn: a speed streak lands on the face and vanishes on contact
    const [k0, k1] = c.streak;
    anim(els.streak, [
      { transform: 'translateY(-90px) scaleY(0.4)', opacity: 0, easing: EASE.fall },
      { offset: 0.3, opacity: 0.9 },
      { offset: (k1 - k0) / (k1 - k0 + 50), transform: 'translateY(0) scaleY(1)', opacity: 1 },
      { transform: 'translateY(0) scaleY(0.1)', opacity: 0 },
    ], k0, k1 - k0 + 50);
    // 'forwards', not 'both': before the strike these keep their CSS opacity 0
    anim(els.glow, [{ opacity: 1, easing: EASE.out }, { opacity: 0 }], s, 320, 'linear', 'forwards');
    anim(els.flash, [{ transform: 'scaleX(0.15)', opacity: 1 }, { transform: 'scaleX(1.25)', opacity: 0 }], s, 280, EASE.out, 'forwards');
    anim(els.ring, [{ transform: 'scale(0.22)', opacity: 0.9 }, { transform: 'scale(1)', opacity: 0 }], s, c.ring, EASE.out, 'forwards');
    if (els.word && c.word !== null) {
      [...els.word.children].forEach((el, i) =>
        anim(el, [{ transform: 'translateY(108%)' }, { transform: 'translateY(0)' }], c.word! + i * 45, 500, EASE.out));
    }
    if (els.ver && c.ver !== null) {
      anim(els.ver, [{ transform: 'translateY(6px)', opacity: 0 }, { transform: 'translateY(0)', opacity: 1 }], c.ver, 320, EASE.out);
    }
    // hide the title bar's brand until the mark lands there
    for (const el of [titleMark, titleName]) {
      if (el) anim(el, [{ opacity: 0 }, { opacity: 0 }], 0, 1, 'linear', 'both', titleAnims);
    }
  }

  function clearTitle() {
    for (const a of titleAnims) a.cancel();
    titleAnims.length = 0;
  }

  function buildFlight(e: Exit) {
    flight = true;
    const at = e.timeline;
    const d = e.duration;
    anim(els.backdrop, [{ opacity: 1 }, { opacity: 0 }], at, d, EASE.fade);
    anim(els.canvas, [{ opacity: 1 }, { opacity: 0 }], at, d, EASE.fade);
    if (els.word) anim(els.word, [{ opacity: 1 }, { opacity: 0 }], at, 160, EASE.std);
    if (els.ver) anim(els.ver, [{ opacity: 1 }, { opacity: 0 }], at, 120, EASE.std);
    // X and Y on different easings make the path an arc instead of a straight line
    const target = titleMark?.getBoundingClientRect();
    const dx = target ? target.left - slot.left : 0;
    const dy = target ? target.top - slot.top : 0;
    const scale = target ? target.width / slot.width : 1;
    anim(els.flyer, [{ transform: 'translateX(0)' }, { transform: `translateX(${dx}px)` }], at, d, EASE.travel);
    anim(els.flyerY, [{ transform: 'translateY(0) scale(1)' }, { transform: `translateY(${dy}px) scale(${scale})` }], at, d, EASE.rise);
    // swap to the title bar's own mark for the last frames so the hand-over doesn't show
    anim(els.flyerY, [{ opacity: 1 }, { opacity: 0 }], at + d - 50, 50);
    clearTitle();
    if (titleMark) anim(titleMark, [{ opacity: 0 }, { opacity: 1 }], at + d - 50, 50, 'linear', 'both', titleAnims);
    if (titleName) anim(titleName, [{ opacity: 0 }, { opacity: 1 }], at + d * 0.35, d * 0.65, EASE.std, 'both', titleAnims);
  }

  // The lockup moves when the window resizes or the wordmark's font arrives; the flight keeps the geometry it started with.
  const layout = new ResizeObserver(() => {
    if (flight) return;
    place();
    drawSparks(lastT);
  });
  for (const el of [els.backdrop, els.slot.parentElement, els.titlebar]) if (el) layout.observe(el);

  place();
  if (!reduced) build();

  return {
    seek(t) {
      lastT = t;
      for (const a of anims) a.currentTime = t;
      for (const a of titleAnims) a.currentTime = t;
      drawSparks(t);
    },
    exit(e) {
      if (e.kind === 'flight') return buildFlight(e);
      // fade or skip: fade out from wherever we are and bring the title bar's brand back with it
      const easing = e.kind === 'skip' ? 'ease-out' : EASE.fade;
      const brand = [titleMark, titleName].map((el) => (el ? ([el, getComputedStyle(el).opacity] as const) : null));
      clearTitle();
      for (const item of brand) {
        if (item && item[1] !== '1') anim(item[0], [{ opacity: item[1] }, { opacity: 1 }], e.timeline, e.duration, easing, 'both', titleAnims);
      }
      anim(els.root, [{ opacity: getComputedStyle(els.root).opacity }, { opacity: 0 }], e.timeline, e.duration, easing);
    },
    destroy() {
      layout.disconnect();
      for (const a of anims) a.cancel();
      clearTitle();
      anims.length = 0;
    },
  };
}
