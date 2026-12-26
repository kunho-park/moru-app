import { basename, type Locale, type MapPicture, type ReviewPlaces, type ReviewRow, type RowId } from './ipc';
import { laneName } from './laneFiles.svelte';
import { mapCause } from './mapCopy';
import { MAP_PICTURES_FILE } from './scope';

export { MAP_PICTURES_FILE };

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
type Words = readonly [string, string, string, string];

const leftReasons: Record<string, Words> = {
  'the letters of this text were not found in its picture': [
    '그림에서 원래 글자 자리를 찾지 못했어요',
    'Could not find the original text in the picture',
    '画像内で元の文字の位置を見つけられませんでした',
    '未在图片中找到原文位置',
  ],
  'no font has the letters of this translation': [
    '이 번역의 글자를 그릴 글꼴이 없어요',
    'No font has the characters in this translation',
    'この訳文の文字を描けるフォントがありません',
    '没有可绘制此译文字符的字体',
  ],
  'its letters have more colours than new ones could': [
    '글자마다 색이 다른 로고라 원본으로 두었어요',
    'Multicolor logo text, so the original was kept',
    '文字ごとに色が違うロゴのため元の画像にしました',
    '文字为多色标志，已保留原图',
  ],
  "its letters can't be told from what they stand on": [
    '글자와 배경이 섞여 구분하기 어려워요',
    'Letters blend into the background and could not be separated',
    '文字と背景の境目が分けられませんでした',
    '文字与背景难以分离',
  ],
  'a translation would hardly be seen in its place': [
    '이 자리에 번역을 그리면 글자가 잘 안 보여요',
    'Translated text would be hard to read here',
    'ここに訳文を描くと読みにくくなります',
    '在此处绘制译文会难以看清',
  ],
  'a line that belongs to it stays as it was': [
    '함께 있는 다른 줄을 바꾸지 못해 같이 원본으로 두었어요',
    'Another line in the same block could not be replaced, so both stay original',
    '同じまとまりの別の行を置き換えられないため、元のままにしました',
    '同一段中的另一行无法替换，因此一并保留原文',
  ],
  'nobody else could draw this picture': [
    '이 컴퓨터에서만 그릴 수 있는 그림이에요',
    'Only this computer can draw this picture',
    'このパソコンでしか描けない画像です',
    '只有这台电脑能绘制此图片',
  ],
};

/** As moru-runtime's `lettering.rs` says it; why comes behind it. */
const missingFont = /^the font (.+) could not be fetched: /;
const imagePath = /\.(?:png|webp|jpe?g)$/i;
const pictureKeyPattern = /^(.+)\.\d+_text$/;

const words = {
  fontMissing: ['{font} 글꼴을 받지 못했어요', 'Could not download the font {font}', 'フォント {font} を取得できませんでした', '未能下载字体 {font}'],
  notDrawnFallback: ['그림에 그려 넣지 못했어요', 'Could not draw into the picture', '画像に描き込めませんでした', '未能绘制到图片中'],
  pictureGone: ['이 그림을 찾을 수 없어요', 'This picture is no longer available', 'この画像が見つかりません', '找不到这张图片'],
  pictureBusy: ['다른 작업이 끝난 뒤 다시 불러와요', 'Busy with another task', '他の処理が終わってから再読み込みします', '正在等待其他操作完成'],
  pictureError: ['그림을 불러오지 못했어요', 'Could not load the picture', '画像を読み込めませんでした', '无法加载图片'],
  originMenu: ['메뉴', 'Menu', 'メニュー', '菜单'],
} satisfies Record<string, Words>;

export type PicturePlaceMap = ReadonlyMap<string, ReviewPlaces['files'][number]>;

export type PictureGroup = {
  picture: string;
  /** The scan file holding this picture (`level.dat!/pictures` for maps, or the image path for modpacks). */
  file: string;
  rows: ReviewRow[];
  /** Changes whenever any row of this picture changes, so previews redraw. */
  revision: string;
  translated: number;
  issues: number;
  edited: number;
};

/** Whether `file` belongs to pictures (a map's wall pictures, or a modpack image with `kind: 'pictures'`). */
export function isPictureFile(file: string, places?: PicturePlaceMap): boolean {
  if (file === MAP_PICTURES_FILE) return true;
  const place = places?.get(file);
  if (place) return place.kind === 'pictures';
  return imagePath.test(file);
}

/** The picture id behind a map or modpack picture row (`<picture id>.<number>_text`), else null. */
export function pictureIdOf(id: Pick<RowId, 'file' | 'key'>, places?: PicturePlaceMap): string | null {
  if (!isPictureFile(id.file, places)) return null;
  const match = pictureKeyPattern.exec(id.key);
  return match?.[1] ?? null;
}

export function isPictureRow(row: Pick<ReviewRow, 'id'>, places?: PicturePlaceMap): boolean {
  return pictureIdOf(row.id, places) !== null;
}

/** Fingerprint of a picture's lines so any edit, commit, undo or retranslation asks for a fresh image. */
export function pictureRevision(rows: readonly ReviewRow[]): string {
  return rows.map(row => `${row.id.key}\0${row.revision}\0${row.status}\0${row.translated_text ?? ''}`).join('\n');
}

/** Group picture rows by picture id, keeping picture and reading order intact. */
export function groupPictureRows(rows: readonly ReviewRow[], places?: PicturePlaceMap): PictureGroup[] {
  const byPicture = new Map<string, { file: string; rows: ReviewRow[] }>();
  for (const row of rows) {
    const picture = pictureIdOf(row.id, places);
    if (!picture) continue;
    const entry = byPicture.get(picture);
    if (entry) entry.rows.push(row);
    else byPicture.set(picture, { file: row.id.file, rows: [row] });
  }
  const groups: PictureGroup[] = [];
  for (const [picture, { file, rows: list }] of byPicture) {
    let translated = 0;
    let issues = 0;
    let edited = 0;
    for (const row of list) {
      if (row.translated_text !== null && row.status !== 'failed') translated++;
      if (row.status === 'failed' || row.status === 'warning') issues++;
      if (row.changed) edited++;
    }
    groups.push({ picture, file, rows: list, revision: pictureRevision(list), translated, issues, edited });
  }
  return groups;
}

/** Distinct picture ids that have at least one translated row, in reading order. */
export function translatedPictureIds(rows: readonly ReviewRow[], places?: PicturePlaceMap): string[] {
  const ids: string[] = [];
  const seen = new Set<string>();
  for (const row of rows) {
    const picture = pictureIdOf(row.id, places);
    if (!picture || seen.has(picture)) continue;
    if (row.translated_text === null || row.status === 'failed') continue;
    seen.add(picture);
    ids.push(picture);
  }
  return ids;
}

/** Where a picture comes from: `그림 N` for map wall pictures, or the mod / menu name + filename for modpack pictures. */
export function pictureOrigin(
  group: Pick<PictureGroup, 'file'>,
  indexNum: number,
  places: PicturePlaceMap | undefined,
  locale: Locale,
  numberedTitle: (n: number) => string,
): { title: string; file: string | null } {
  if (group.file === MAP_PICTURES_FILE) {
    return { title: numberedTitle(indexNum + 1), file: null };
  }
  const fileName = basename(group.file);
  const modName = places?.get(group.file)?.name;
  if (modName) {
    return { title: modName, file: fileName };
  }
  const lower = group.file.toLowerCase();
  if (lower.includes('fancymenu') || lower.includes('/menu') || lower.startsWith('config/')) {
    return { title: words.originMenu[index[locale]], file: fileName };
  }
  const friendly = laneName(group.file, locale);
  return { title: friendly || fileName, file: friendly && friendly !== fileName ? fileName : null };
}

/** Display size in CSS pixels: enlarged by whole integer steps when coarse pixel art, or scaled smoothly when soft-edged. */
export function pixelDisplaySize(
  width: number,
  height: number,
  maxWidth: number,
  maxHeight: number,
  maxZoom = 4,
  coarse = true,
): { width: number; height: number; zoom: number } {
  if (width <= 0 || height <= 0 || maxWidth <= 0 || maxHeight <= 0) {
    return { width: Math.max(0, width), height: Math.max(0, height), zoom: 1 };
  }
  const fit = Math.min(maxWidth / width, maxHeight / height);
  if (!coarse) {
    const scale = Math.min(1, fit);
    return {
      width: Math.max(1, Math.round(width * scale)),
      height: Math.max(1, Math.round(height * scale)),
      zoom: scale,
    };
  }
  if (fit >= 1) {
    const zoom = Math.max(1, Math.min(maxZoom, Math.floor(fit)));
    return { width: width * zoom, height: height * zoom, zoom };
  }
  return {
    width: Math.max(1, Math.round(width * fit)),
    height: Math.max(1, Math.round(height * fit)),
    zoom: fit,
  };
}

/** Plain-language explanation for a `MapPicture['left']` reason string. */
export function pictureLeftReason(raw: string, locale: Locale): string {
  const col = index[locale];
  const parts = raw.split('; ').map(part => part.trim()).filter(Boolean);
  const translated = new Set<string>();
  for (const part of parts) {
    const font = missingFont.exec(part)?.[1];
    const known = Object.hasOwn(leftReasons, part) ? leftReasons[part]![col] : words.notDrawnFallback[col];
    translated.add(font ? words.fontMissing[col].replace('{font}', font) : known);
  }
  return translated.size ? [...translated].join(' · ') : words.notDrawnFallback[col];
}

/** Index `left` entries by row key for fast lookup next to each row editor. */
export function leftByKey(picture: Pick<MapPicture, 'left'> | null | undefined): Map<string, string> {
  const map = new Map<string, string>();
  if (!picture) return map;
  for (const [key, reason] of picture.left) map.set(key, reason);
  return map;
}

export function pictureErrorKind(detail: string): 'gone' | 'busy' | 'error' {
  if (/^picture-gone:/i.test(detail)) return 'gone';
  if (/^busy:/i.test(detail) || /Another operation is still using this job/i.test(detail)) return 'busy';
  return 'error';
}

export function pictureErrorText(detail: string, locale: Locale): string {
  const col = index[locale];
  const kind = pictureErrorKind(detail);
  if (kind === 'gone') return words.pictureGone[col];
  if (kind === 'busy') return words.pictureBusy[col];
  return mapCause(detail, locale) ?? words.pictureError[col];
}
