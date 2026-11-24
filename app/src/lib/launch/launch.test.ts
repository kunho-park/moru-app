import { describe, expect, test } from 'bun:test';
import {
  begin,
  Launch,
  type LaunchStore,
  launchMode,
  markReady,
  openLaunch,
  phaseAt,
  REDUCED_FADE,
  SKIP_FADE,
  settle,
  skip,
  TIMING,
  timelineAt,
} from './launch';
import { CORE_READY_EVENT, coreReady, type ListenCoreReady } from './ready';
import { INTRO_SEEN_KEY, webStorageLaunchStore } from './store';

function memoryStore(seen = false) {
  const writes: number[] = [];
  const store: LaunchStore = {
    readIntroSeen: async () => seen,
    writeIntroSeen: async () => {
      seen = true;
      writes.push(writes.length + 1);
    },
  };
  return { store, writes, seen: () => seen };
}

function harness(opts: { seen?: boolean; reduced?: boolean } = {}) {
  const clock = { t: 0, now: () => clock.t };
  const mem = memoryStore(opts.seen);
  let resolveReady!: () => void;
  const ready = new Promise<void>((r) => (resolveReady = r));
  return { clock, mem, ready, resolveReady, reduced: opts.reduced ?? false };
}

describe('mode', () => {
  test('first launch plays the full intro, later launches the short one', async () => {
    expect(launchMode(false)).toBe('first');
    expect(launchMode(true)).toBe('short');
    const clock = { now: () => 0 };
    expect((await openLaunch({ store: memoryStore(false).store, reduced: false, clock })).mode).toBe('first');
    expect((await openLaunch({ store: memoryStore(true).store, reduced: false, clock })).mode).toBe('short');
  });
});

describe('exit timing', () => {
  test('an early core waits for the minimum', () => {
    let s = markReady(begin('first', false, 0), 100);
    expect(s.exit).toBeNull();
    s = settle(s, TIMING.first.min - 1);
    expect(s.exit).toBeNull();
    s = settle(s, TIMING.first.min + 16); // first frame after the minimum: the exit is pinned to the minimum, not the frame
    expect(s.exit).toEqual({ kind: 'flight', at: TIMING.first.min, timeline: TIMING.first.min, duration: TIMING.first.exit });
    expect(phaseAt(s, TIMING.first.min + 100)).toBe('exiting');
    expect(phaseAt(s, TIMING.first.min + TIMING.first.exit)).toBe('done');
  });

  test('first launch always plays the whole lockup, even when the core is ready early', () => {
    expect(TIMING.first.min).toBe(TIMING.first.hold);
    const s = markReady(begin('first', false, 0), 1500);
    expect(s.exit).toBeNull();
    expect(settle(s, TIMING.first.min).exit).toMatchObject({ kind: 'flight', at: TIMING.first.min, timeline: TIMING.first.hold });
  });

  test('a late core holds the finished lockup, then leaves from the hold frame', () => {
    let s = begin('first', false, 0);
    expect(phaseAt(s, 1000)).toBe('playing');
    expect(phaseAt(s, 2500)).toBe('holding');
    expect(timelineAt(s, 2500)).toBe(TIMING.first.hold);
    s = settle(s, 2900);
    expect(s.exit).toBeNull();
    s = markReady(s, 3000);
    expect(s.exit).toEqual({ kind: 'flight', at: 3000, timeline: TIMING.first.hold, duration: TIMING.first.exit });
    expect(timelineAt(s, 3100)).toBe(TIMING.first.hold + 100);
    expect(phaseAt(s, 3000 + TIMING.first.exit)).toBe('done');
  });

  test('the short intro has its own minimum', () => {
    let s = markReady(begin('short', false, 0), 0);
    expect(settle(s, 499).exit).toBeNull();
    s = settle(s, 500);
    expect(s.exit).toEqual({ kind: 'flight', at: 500, timeline: 500, duration: TIMING.short.exit });
    expect(phaseAt(s, 800)).toBe('done');
  });

  test('reduced motion: no minimum, a 180 ms fade once ready', () => {
    const early = markReady(begin('first', true, 0), 50);
    expect(early.exit).toEqual({ kind: 'fade', at: 50, timeline: 50, duration: REDUCED_FADE });
    expect(phaseAt(early, 50 + REDUCED_FADE)).toBe('done');
    const late = markReady(begin('short', true, 0), 2000);
    expect(late.exit).toMatchObject({ kind: 'fade', at: 2000, duration: REDUCED_FADE });
  });
});

describe('skip', () => {
  test('ends the intro within SKIP_FADE, from where it is', () => {
    const s = skip(begin('first', false, 0), 700);
    expect(s.exit).toEqual({ kind: 'skip', at: 700, timeline: 700, duration: SKIP_FADE });
    expect(phaseAt(s, 700 + SKIP_FADE - 1)).toBe('exiting');
    expect(phaseAt(s, 700 + SKIP_FADE)).toBe('done');
    expect(SKIP_FADE).toBeLessThanOrEqual(160);
  });

  test('works while holding for the core, and a repeat press changes nothing', () => {
    const s = skip(begin('first', false, 0), 5000);
    expect(s.exit).toMatchObject({ kind: 'skip', at: 5000, timeline: TIMING.first.hold });
    expect(skip(s, 5050)).toBe(s);
  });

  test('cuts a long exit short but keeps one about to finish', () => {
    const start = TIMING.first.min;
    const exiting = settle(markReady(begin('first', false, 0), 1200), start);
    expect(skip(exiting, start + 50).exit).toMatchObject({ kind: 'skip', at: start + 50 });
    expect(skip(exiting, start + 450)).toBe(exiting);
  });
});

describe('Launch', () => {
  test('first launch: ready → exit after the minimum, introSeen written once when done', async () => {
    const h = harness();
    const launch = await openLaunch({ store: h.mem.store, reduced: false, clock: h.clock });
    launch.start(h.ready);
    h.clock.t = 300;
    h.resolveReady();
    await h.ready;
    expect(launch.tick().readyAt).toBe(300);
    expect(launch.phase()).toBe('playing');
    h.clock.t = TIMING.first.min + 10;
    expect(launch.tick().exit).toMatchObject({ kind: 'flight', at: TIMING.first.min });
    expect(h.mem.writes).toEqual([]);
    h.clock.t = TIMING.first.min + TIMING.first.exit;
    launch.tick();
    expect(launch.phase()).toBe('done');
    launch.tick();
    expect(h.mem.writes).toEqual([1]);
    expect(h.mem.seen()).toBe(true);
  });

  test('closing mid-intro keeps introSeen unset', async () => {
    const h = harness();
    const launch = await openLaunch({ store: h.mem.store, reduced: false, clock: h.clock });
    launch.start(h.ready);
    h.clock.t = 900;
    launch.tick();
    expect(h.mem.seen()).toBe(false);
  });

  test('a skipped first intro counts as seen', async () => {
    const h = harness();
    const launch = await openLaunch({ store: h.mem.store, reduced: false, clock: h.clock });
    launch.start(h.ready);
    h.clock.t = 400;
    launch.skip();
    h.clock.t = 400 + SKIP_FADE;
    launch.tick();
    expect(h.mem.writes).toEqual([1]);
  });

  test('a relaunch never writes', async () => {
    const h = harness({ seen: true });
    const launch = await openLaunch({ store: h.mem.store, reduced: false, clock: h.clock });
    expect(launch.mode).toBe('short');
    launch.start(h.ready);
    h.resolveReady();
    await h.ready;
    h.clock.t = 900;
    launch.tick();
    expect(launch.phase()).toBe('done');
    expect(h.mem.writes).toEqual([]);
  });

  test('a failed boot still ends the intro', async () => {
    const h = harness({ reduced: true });
    const launch = new Launch('first', { store: h.mem.store, reduced: true, clock: h.clock });
    h.clock.t = 10;
    const failed = Promise.reject(new Error('core exited'));
    launch.start(failed);
    await failed.catch(() => {});
    expect(launch.tick().exit).toMatchObject({ kind: 'fade', at: 10 });
  });

  test('reduced motion persists like the full intro', async () => {
    const h = harness({ reduced: true });
    const launch = await openLaunch({ store: h.mem.store, reduced: true, clock: h.clock });
    launch.start(h.ready);
    h.resolveReady();
    await h.ready;
    expect(launch.tick().exit?.kind).toBe('fade');
    h.clock.t = REDUCED_FADE;
    launch.tick();
    expect(h.mem.writes).toEqual([1]);
  });

  test('must be started before it is read', () => {
    const launch = new Launch('first', { store: memoryStore().store, reduced: false, clock: { now: () => 0 } });
    expect(() => launch.tick()).toThrow();
  });
});

describe('webStorageLaunchStore', () => {
  test('round-trips the flag', async () => {
    const map = new Map<string, string>();
    const store = webStorageLaunchStore({ getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v) });
    expect(await store.readIntroSeen()).toBe(false);
    await store.writeIntroSeen();
    expect(map.get(INTRO_SEEN_KEY)).toBe('1');
    expect(await store.readIntroSeen()).toBe(true);
  });

  test('a refusing storage means a full intro', async () => {
    const store = webStorageLaunchStore({
      getItem: () => {
        throw new Error('denied');
      },
      setItem: () => {
        throw new Error('quota');
      },
    });
    expect(await store.readIntroSeen()).toBe(false);
    await store.writeIntroSeen();
  });
});

describe('coreReady', () => {
  test('resolves on the first core://ready and stops listening', async () => {
    let handler: (() => void) | null = null;
    let unlistened = 0;
    const listen: ListenCoreReady = async (event, h) => {
      expect(event).toBe(CORE_READY_EVENT);
      handler = h;
      return () => void unlistened++;
    };
    let resolved = false;
    const ready = coreReady(listen).then(() => (resolved = true));
    await Promise.resolve();
    expect(resolved).toBe(false);
    (handler as unknown as () => void)();
    (handler as unknown as () => void)();
    await ready;
    expect(resolved).toBe(true);
    expect(unlistened).toBe(1);
  });
});
