// Which launch intro plays, when it leaves and how a skip ends it. Kept free of the DOM so the timing rules can be tested.
// Times are ms. Wall times come from the clock; the timeline is the choreography's own clock: it stops at `hold` while the
// core is still booting, so a slow start freezes on the finished logo instead of looping or cutting away.

export type LaunchMode = 'first' | 'short';

export interface LaunchTiming {
  /** Never leave before this: the intro must not flash. */
  readonly min: number;
  /** The choreography is finished here; a late core holds this frame. */
  readonly hold: number;
  /** Cross-fade and mark flight into the title bar. */
  readonly exit: number;
}

// First launch always plays the whole lockup (min = hold); a fast core only shortens relaunches.
export const TIMING: Readonly<Record<LaunchMode, LaunchTiming>> = {
  first: { min: 1760, hold: 1760, exit: 520 },
  short: { min: 500, hold: 500, exit: 300 },
};
/** Reduced motion: the static lockup fades out once ready, no minimum. */
export const REDUCED_FADE = 180;
/** Any key or press outside the title bar: out in this long, from wherever the intro is. */
export const SKIP_FADE = 140;

export type ExitKind = 'flight' | 'fade' | 'skip';

export interface Exit {
  readonly kind: ExitKind;
  /** Wall time the exit starts. */
  readonly at: number;
  /** Timeline position when it starts. */
  readonly timeline: number;
  readonly duration: number;
}

export interface LaunchState {
  readonly mode: LaunchMode;
  readonly reduced: boolean;
  readonly startedAt: number;
  readonly readyAt: number | null;
  readonly exit: Exit | null;
}

export type LaunchPhase = 'playing' | 'holding' | 'exiting' | 'done';

export function launchMode(introSeen: boolean): LaunchMode {
  return introSeen ? 'short' : 'first';
}

export function begin(mode: LaunchMode, reduced: boolean, now: number): LaunchState {
  return { mode, reduced, startedAt: now, readyAt: null, exit: null };
}

/** Timeline position at wall time `now`. */
export function timelineAt(s: LaunchState, now: number): number {
  if (s.exit) return s.exit.timeline + Math.max(0, now - s.exit.at);
  return Math.min(Math.max(0, now - s.startedAt), TIMING[s.mode].hold);
}

/** Starts the exit once the core is ready and the minimum has passed: at max(start + minimum, ready). */
export function settle(s: LaunchState, now: number): LaunchState {
  if (s.exit || s.readyAt === null) return s;
  const earliest = s.startedAt + (s.reduced ? 0 : TIMING[s.mode].min);
  if (now < earliest) return s;
  const at = Math.max(earliest, s.readyAt);
  const timeline = Math.min(at - s.startedAt, TIMING[s.mode].hold);
  const exit: Exit = s.reduced
    ? { kind: 'fade', at, timeline, duration: REDUCED_FADE }
    : { kind: 'flight', at, timeline, duration: TIMING[s.mode].exit };
  return { ...s, exit };
}

export function markReady(s: LaunchState, now: number): LaunchState {
  if (s.readyAt !== null) return s;
  return settle({ ...s, readyAt: now }, now);
}

/** Ends the intro within SKIP_FADE; an exit that would finish sooner anyway is kept. */
export function skip(s: LaunchState, now: number): LaunchState {
  if (s.exit && s.exit.at + s.exit.duration <= now + SKIP_FADE) return s;
  return { ...s, exit: { kind: 'skip', at: now, timeline: timelineAt(s, now), duration: SKIP_FADE } };
}

export function phaseAt(s: LaunchState, now: number): LaunchPhase {
  if (s.exit) return now >= s.exit.at + s.exit.duration ? 'done' : now >= s.exit.at ? 'exiting' : 'holding';
  return now - s.startedAt >= TIMING[s.mode].hold ? 'holding' : 'playing';
}

/** Where `introSeen` lives: localStorage in the browser shell, the Tauri store in the desktop app. */
export interface LaunchStore {
  readIntroSeen(): Promise<boolean>;
  writeIntroSeen(): Promise<void>;
}

export interface Clock {
  now(): number;
}

export interface LaunchOptions {
  readonly store: LaunchStore;
  readonly reduced: boolean;
  readonly clock: Clock;
}

export class Launch {
  readonly mode: LaunchMode;
  readonly reduced: boolean;
  readonly #store: LaunchStore;
  readonly #clock: Clock;
  #state: LaunchState | null = null;
  #persisted = false;

  constructor(mode: LaunchMode, { store, reduced, clock }: LaunchOptions) {
    this.mode = mode;
    this.reduced = reduced;
    this.#store = store;
    this.#clock = clock;
  }

  /** Starts the clock at the intro's first frame; the exit waits for `ready` (a failed boot ends the intro too, to show its error). */
  start(ready: Promise<void>): void {
    if (this.#state) return;
    this.#state = begin(this.mode, this.reduced, this.#clock.now());
    const onReady = () => {
      if (this.#state) this.#state = markReady(this.#state, this.#clock.now());
    };
    ready.then(onReady, onReady);
  }

  /** Advances to now; persists `introSeen` once the first full intro has ended (finished or skipped). */
  tick(): LaunchState {
    const now = this.#clock.now();
    const s = settle(this.#started(), now);
    this.#state = s;
    if (this.mode === 'first' && !this.#persisted && phaseAt(s, now) === 'done') {
      this.#persisted = true;
      void this.#store.writeIntroSeen();
    }
    return s;
  }

  skip(): void {
    this.#state = skip(this.#started(), this.#clock.now());
  }

  timeline(): number {
    return timelineAt(this.#started(), this.#clock.now());
  }

  phase(): LaunchPhase {
    return phaseAt(this.#started(), this.#clock.now());
  }

  #started(): LaunchState {
    if (!this.#state) throw new Error('Launch.start() was not called');
    return this.#state;
  }
}

/** Reads `introSeen` and decides the mode before the first frame. */
export async function openLaunch(options: LaunchOptions): Promise<Launch> {
  return new Launch(launchMode(await options.store.readIntroSeen()), options);
}
