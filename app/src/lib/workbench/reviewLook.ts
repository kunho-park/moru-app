import { fmt } from './flowCopy';
import type { Locale, LookDraft, PlaceLook, ReviewRow } from './ipc';
import type { LookState } from './mapLookShelf.svelte';
import { pictureIdOf, pictureOrigin } from './mapPictures';
import type { PictureState } from './mapPictureShelf.svelte';
import { reviewCopy } from './reviewCopy';
import type { ReviewDesk } from './ReviewDesk.svelte';

/** What stands beside a line or a group in Review to show how it looks in the game:
 * wall pictures or rendered signs, books, item tooltips, text displays, chat lines, dialogs… */
export type RowLook =
  | {
    kind: 'picture';
    picture: string;
    revision: string;
    entry: PictureState | null;
    label: string;
    onRetry: () => void;
  }
  | {
    kind: 'game';
    file: string;
    key: string;
    revision: string;
    entry: LookState | null;
    onRetry: () => void;
  };

export function isMapLookCandidate(row: ReviewRow, desk: ReviewDesk, isMap = false): boolean {
  if (pictureIdOf(row.id, desk.places) !== null) return false;
  if (isMap) return true;
  if (row.id.file.startsWith('level.dat!/')) return true;
  return desk.places.get(row.id.file)?.kind === 'world';
}

export function rowLookRevision(row: ReviewRow): string {
  return `${row.revision}\0${row.status}\0${row.translated_text ?? ''}`;
}

/** Resolve the in-game look for `row` in `desk`, or null when the row has none (including `look-gone`). */
export function rowLook(
  row: ReviewRow | null,
  desk: ReviewDesk,
  locale: Locale,
  options: { isMap?: boolean; texts?: readonly LookDraft[] } = {},
): RowLook | null {
  if (!row) return null;
  const picture = pictureIdOf(row.id, desk.places);
  if (picture) {
    const group = desk.pictureGroupById.get(picture);
    const index = desk.pictureGroups.findIndex(item => item.picture === picture);
    const revision = group?.revision ?? '';
    const num = new Intl.NumberFormat(locale);
    const copy = reviewCopy(locale);
    const origin = pictureOrigin(
      { file: group?.file ?? row.id.file },
      index >= 0 ? index : 0,
      desk.places,
      locale,
      n => fmt(copy.pictureTitle, { n: num.format(n) }),
    );
    return {
      kind: 'picture',
      picture,
      revision,
      entry: desk.pictures.get(picture) ?? null,
      label: origin.file ? `${origin.title} · ${origin.file}` : origin.title,
      onRetry: () => { void desk.pictures.load(picture, revision); },
    };
  }
  if (!isMapLookCandidate(row, desk, options.isMap)) return null;
  const entry = desk.looks.get(row.id.file, row.id.key) ?? null;
  if (entry?.status === 'gone') return null;
  const revision = rowLookRevision(row);
  const texts = options.texts ?? [];
  return {
    kind: 'game',
    file: row.id.file,
    key: row.id.key,
    revision,
    entry,
    onRetry: () => { void desk.looks.load(row.id.file, row.id.key, revision, texts); },
  };
}

/** Build a picture look directly for one picture group in the Pictures tab. */
export function pictureGroupLook(
  picture: string,
  file: string,
  revision: string,
  index: number,
  desk: ReviewDesk,
  locale: Locale,
): RowLook {
  const num = new Intl.NumberFormat(locale);
  const copy = reviewCopy(locale);
  const origin = pictureOrigin(
    { file },
    index,
    desk.places,
    locale,
    n => fmt(copy.pictureTitle, { n: num.format(n) }),
  );
  return {
    kind: 'picture',
    picture,
    revision,
    entry: desk.pictures.get(picture) ?? null,
    label: origin.file ? `${origin.title} · ${origin.file}` : origin.title,
    onRetry: () => { void desk.pictures.load(picture, revision); },
  };
}

/** Find which index inside `place.rows` matches `(file, key)`, or null if absent. */
export function placeRowIndex(place: PlaceLook | null | undefined, file: string, key: string): number | null {
  if (!place) return null;
  const idx = place.rows.findIndex(ref => ref.file === file && ref.key === key);
  return idx >= 0 ? idx : null;
}
