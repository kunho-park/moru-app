import type { Locale, Withheld } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  rows: ['원문으로 남은 줄', 'Left in source text', '原文のまま残った行', '保留原文的行'],
  files: ['빠진 파일', 'Files left out', '含まれなかったファイル', '未包含的文件'],
  open: ['검수에서 열기', 'Open in review', '校正で開く', '在审校中打开'],
  diskFull: ['디스크 공간 부족', 'Disk full', 'ディスクの空き不足', '磁盘空间不足'],
  readOnly: ['읽기 전용 위치', 'Read-only location', '読み取り専用の場所', '只读位置'],
} satisfies Record<string, readonly [string, string, string, string]>;

type WithheldCopy = Record<keyof typeof words, string>;
export function withheldCopy(locale: Locale): WithheldCopy {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as WithheldCopy;
}

/** Every row that keeps its source text, those of whole files included. */
export function withheldCount(withheld: Withheld): number {
  return withheld.files.reduce((sum, file) => sum + file.rows, withheld.rows.length);
}
