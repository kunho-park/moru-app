import type { Locale, RowId, Withheld } from './ipc';
import { reviewCopy } from './reviewCopy';
import { issueLines } from './reviewText';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  rows: ['원문으로 남은 줄', 'Left in source text', '原文のまま残った行', '保留原文的行'],
  files: ['빠진 파일', 'Files left out', '含まれなかったファイル', '未包含的文件'],
  open: ['검수에서 열기', 'Open in review', '校正で開く', '在审校中打开'],
  notFound: ['파일 없음', 'File not found', 'ファイルなし', '找不到文件'],
  accessDenied: ['접근 권한 없음', 'Access denied', 'アクセス権なし', '没有访问权限'],
  diskFull: ['디스크 공간 부족', 'Disk full', 'ディスクの空き不足', '磁盘空间不足'],
  readOnly: ['읽기 전용 위치', 'Read-only location', '読み取り専用の場所', '只读位置'],
  badName: ['너무 길거나 쓸 수 없는 이름', 'Name too long or not allowed', '長すぎるか使えない名前', '名称过长或不允许'],
  inUse: ['다른 프로그램이 사용 중', 'In use by another program', '別のプログラムが使用中', '其他程序正在使用'],
  isLink: ['링크이거나 일반 파일 · 폴더가 아님', 'A link, not a plain file or folder', 'リンクなど、通常のファイルやフォルダーではない', '链接，不是普通文件或文件夹'],
  samePath: ['같은 경로의 다른 파일 사용', 'Another file with the same path is used', '同じパスの別ファイルを使用', '已使用相同路径的其他文件'],
  unsafePath: ['다른 시스템에서 쓸 수 없는 경로', 'Path not allowed on every system', '他のシステムで使えないパス', '路径在部分系统上不可用'],
  noPlace: ['번역을 넣을 곳이 없는 파일', 'No place to put its translation', '翻訳の入れ先がないファイル', '没有可放置翻译的位置'],
  dataConflict: ['여러 모드가 같은 데이터를 정의함', 'Defined by several mods', '複数の Mod が同じデータを定義', '多个模组定义了相同数据'],
  unknownVersion: ['Minecraft 버전을 알 수 없음', 'Minecraft version unknown', 'Minecraft のバージョン不明', 'Minecraft 版本未知'],
  mixedVersions: ['데이터팩의 Minecraft 버전이 다름', 'Datapacks for different Minecraft versions', 'データパックの Minecraft バージョンが不一致', '数据包的 Minecraft 版本不一致'],
} satisfies Record<string, readonly [string, string, string, string]>;

type WithheldCopy = Record<keyof typeof words, string>;
export function withheldCopy(locale: Locale): WithheldCopy {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as WithheldCopy;
}

/** moru-core's `cause.rs` and the delivery's own reasons. */
const causes = [
  [/^not found$| has no member /, 'notFound'],
  [/^access denied$/, 'accessDenied'],
  [/^disk full$/, 'diskFull'],
  [/^read-only location$/, 'readOnly'],
  [/^name too long or not allowed$/, 'badName'],
  [/^in use by another program$/, 'inUse'],
  [/ is a link or not a plain folder or file$|^not a plain file$/, 'isLink'],
  [/^another file of the same path is delivered$/, 'samePath'],
  [/^the file's path is not allowed on every system$/, 'unsafePath'],
  [/^no resource pack or override can carry this file$|^this file type has no writer yet$/, 'noPlace'],
  [/^several mods or packs define data\//, 'dataConflict'],
  [/^the Minecraft version is unknown/, 'unknownVersion'],
  [/^the source datapacks are for different Minecraft versions$/, 'mixedVersions'],
] as const satisfies readonly (readonly [RegExp, keyof typeof words])[];

/** One file of a delivery's list: `cause` when the whole file stays behind, else the rows that do. */
export type WithheldGroup = {
  file: string;
  cause: string | null;
  count: number;
  rows: { id: RowId; lines: string[] }[];
};

/** Everything a delivery went without: whole files first, then each file with its rows. */
export function withheldGroups(withheld: Withheld, locale: Locale): WithheldGroup[] {
  const copy = withheldCopy(locale);
  const review = reviewCopy(locale);
  const files = withheld.files.map(({ file, reason, rows }): WithheldGroup => {
    const known = causes.find(([pattern]) => pattern.test(reason));
    return { file, cause: known ? copy[known[1]] : reason, count: rows, rows: [] };
  });
  const byFile = new Map<string, WithheldGroup>();
  for (const { id, reasons } of withheld.rows) {
    let group = byFile.get(id.file);
    if (!group) byFile.set(id.file, group = { file: id.file, cause: null, count: 0, rows: [] });
    group.rows.push({ id, lines: issueLines(reasons, review, '', reasons[0] ?? review.missing) });
    group.count++;
  }
  return [...files, ...byFile.values()];
}

/** Every row that keeps its source text, those of whole files included. */
export function withheldCount(withheld: Withheld): number {
  return withheld.files.reduce((sum, file) => sum + file.rows, withheld.rows.length);
}
