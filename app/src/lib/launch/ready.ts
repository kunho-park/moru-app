/** Browser shell: the font is in and the first frame has been painted (a second frame callback only runs after that paint). */
export async function shellReady(fonts: FontFaceSet, frame: (callback: () => void) => unknown): Promise<void> {
  await fonts.load('15px "Pretendard Variable"', '모루');
  await fonts.ready;
  await new Promise<void>((resolve) => frame(() => frame(resolve)));
}

/** Emitted by the desktop core once it accepts commands. */
export const CORE_READY_EVENT = 'core://ready';

/** Shape of `listen` from `@tauri-apps/api/event`, narrowed to the one event. */
export type ListenCoreReady = (event: typeof CORE_READY_EVENT, handler: () => void) => Promise<() => void>;

/** Desktop app: resolves on the first `core://ready` and stops listening. */
export function coreReady(listen: ListenCoreReady): Promise<void> {
  return new Promise((resolve, reject) => {
    let fired = false;
    let unlisten: (() => void) | null = null;
    listen(CORE_READY_EVENT, () => {
      if (fired) return;
      fired = true;
      unlisten?.();
      resolve();
    }).then((stop) => {
      unlisten = stop;
      if (fired) stop();
    }, reject);
  });
}
