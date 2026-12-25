import { fmt } from './flowCopy';
import type { Locale, ReviewRow } from './ipc';
import { pictureIdOf } from './mapPictures';
import type { PictureState } from './mapPictureShelf.svelte';
import { reviewCopy } from './reviewCopy';
import type { ReviewDesk } from './ReviewDesk.svelte';

/** What stands beside a line or a group in Review to show how it looks in the game.
 * Pictures are the first kind; signs, book pages, tooltips, text displays, chat lines and dialogs join here. */
export type RowLook =
  | {
    kind: 'picture';
    picture: string;
    revision: string;
    entry: PictureState | null;
    label: string;
    onRetry: () => void;
  };

/** Resolve the in-game look for `row` in `desk`, or null when the row has none. */
export function rowLook(row: ReviewRow | null, desk: ReviewDesk, locale: Locale): RowLook | null {
  if (!row) return null;
  const picture = pictureIdOf(row.id);
  if (!picture) return null;
  const group = desk.pictureGroupById.get(picture);
  const index = desk.pictureGroups.findIndex(item => item.picture === picture);
  const revision = group?.revision ?? '';
  const num = new Intl.NumberFormat(locale).format(index >= 0 ? index + 1 : 1);
  return {
    kind: 'picture',
    picture,
    revision,
    entry: desk.pictures.get(picture) ?? null,
    label: fmt(reviewCopy(locale).pictureTitle, { n: num }),
    onRetry: () => { void desk.pictures.load(picture, revision); },
  };
}

/** Build a picture look directly for one picture group in the Pictures tab. */
export function pictureGroupLook(
  picture: string,
  revision: string,
  index: number,
  desk: ReviewDesk,
  locale: Locale,
): RowLook {
  const num = new Intl.NumberFormat(locale).format(index + 1);
  return {
    kind: 'picture',
    picture,
    revision,
    entry: desk.pictures.get(picture) ?? null,
    label: fmt(reviewCopy(locale).pictureTitle, { n: num }),
    onRetry: () => { void desk.pictures.load(picture, revision); },
  };
}
