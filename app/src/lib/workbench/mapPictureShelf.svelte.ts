import { SvelteMap } from 'svelte/reactivity';
import { errorText, type DesktopClient, type MapPicture } from './ipc';
import { pictureErrorKind } from './mapPictures';

export type PictureState = {
  status: 'loading' | 'ready' | 'gone' | 'busy' | 'error';
  revision: string;
  data: MapPicture | null;
  refreshing: boolean;
  error: string | null;
};

/** Per-job cache of pictures (map walls and modpack menus/guides). Asks `picture` once per picture and asks again when any of its lines changes. */
export class MapPictureShelf {
  entries = new SvelteMap<string, PictureState>();
  #seq = new Map<string, number>();

  constructor(readonly client: DesktopClient, readonly id: string) {}

  get(picture: string): PictureState | undefined {
    return this.entries.get(picture);
  }

  /** Fetch `picture` if not loaded yet or if `revision` changed since the last fetch. */
  ensure(picture: string, revision: string): Promise<void> {
    const current = this.entries.get(picture);
    if (current && current.revision === revision) return Promise.resolve();
    return this.load(picture, revision);
  }

  /** Force a fresh fetch for `picture`, keeping the previous image visible while redrawing. */
  async load(picture: string, revision: string): Promise<void> {
    const seq = (this.#seq.get(picture) ?? 0) + 1;
    this.#seq.set(picture, seq);
    const prev = this.entries.get(picture);
    const keep = prev?.data ?? null;
    this.entries.set(picture, {
      status: keep ? 'ready' : 'loading',
      revision,
      data: keep,
      refreshing: keep !== null,
      error: null,
    });
    try {
      const data = await this.client.call('picture', { id: this.id, picture });
      if (this.#seq.get(picture) !== seq) return;
      this.entries.set(picture, { status: 'ready', revision, data, refreshing: false, error: null });
    } catch (err) {
      if (this.#seq.get(picture) !== seq) return;
      const detail = errorText(err);
      const kind = pictureErrorKind(detail);
      this.entries.set(picture, {
        status: kind,
        revision,
        data: kind === 'gone' ? null : keep,
        refreshing: false,
        error: detail,
      });
    }
  }
}
