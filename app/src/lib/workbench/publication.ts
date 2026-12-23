import { basename, type ExportKind, type ExportResult, type Job, type Locale, type Publication, type ReviewPreview, type ReviewRow, type RowId, type RunResult, type Stats } from './ipc';
import { blocked } from './reviewText';
import { reviewFigures } from './runFigures';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  share: ['번역 공유', 'Share translation', '翻訳を共有', '分享翻译'],
  shareMods: ['모드별 리소스팩도 함께 공유', 'Also share each mod’s resource pack', 'Mod ごとのリソースパックも共有', '同时分享各模组的资源包'],
  shareModsSignIn: ['모드별 공유 · 로그인 필요', 'Per-mod sharing · sign-in needed', 'Mod ごとの共有 · ログインが必要', '按模组分享 · 需要登录'],
  modsShared: ['모드별 {shared}개 · 건너뜀 {skipped}개', 'Per mod {shared} · skipped {skipped}', 'Mod 別 {shared} 件 · スキップ {skipped} 件', '按模组 {shared} 个 · 跳过 {skipped} 个'],
  modsFailed: ['실패 {failed}개', 'failed {failed}', '失敗 {failed} 件', '失败 {failed} 个'],
  modsUnknown: ['응답 없음 {unknown}개', 'no response {unknown}', '応答なし {unknown} 件', '无响应 {unknown} 个'],
  modsSharing: ['모드별 팩 올리는 중', 'Sharing mod packs', 'Mod 別パックを共有中', '正在分享模组包'],
  prepare: ['올리기…', 'Publish…', '公開する…', '发布…'],
  shareOnMoru: ['모루에 공개…', 'Publish to moru…', 'moru に公開する…', '发布到 moru…'],
  reviewUpload: ['공개 확인', 'Publication details', '公開の詳細', '发布详情'],
  published: ['번역을 올렸어요', 'Translation published', '翻訳を公開しました', '翻译已发布'],
  openPublication: ['브라우저에서 보기', 'Open in browser', 'ブラウザーで見る', '在浏览器中打开'],
  opening: ['브라우저 여는 중', 'Opening browser', 'ブラウザーを開いています', '正在打开浏览器'],
  excludedFiles: ['제외한 미지원 원본 파일: {count}개', 'Unsupported source files excluded: {count}', '除外した非対応の元ファイル：{count} 件', '已排除的不受支持源文件：{count} 个'],
  withheld: ['원문 유지 {count}줄', 'Source text kept: {count} rows', '原文のまま：{count} 行', '保留原文：{count} 行'],
  account: ['Discord 계정 (선택)', 'Discord account (optional)', 'Discord アカウント（任意）', 'Discord 账号（可选）'],
  submit: ['번역 공개하기', 'Publish translation', '翻訳を公開する', '发布翻译'],
  uploading: ['번역을 올리는 중', 'Publishing translation', '翻訳を公開しています', '正在发布翻译'],
  failed: ['번역을 올리지 못했어요.', 'Could not publish the translation.', '翻訳を公開できませんでした。', '未能发布翻译。'],
  notCompleted: ['번역을 마친 작업만 올릴 수 있어요.', 'Only a completed translation can be published.', '翻訳が完了した作業だけを公開できます。', '只能发布已完成的翻译。'],
  sourceChanged: ['번역한 뒤 모드팩 파일이 바뀌었어요. 바뀐 모드팩을 번역해 주세요.', 'The modpack files changed after translation. Translate the changed modpack.', '翻訳後に Modpack のファイルが変わりました。変更後の Modpack を翻訳してください。', '翻译后整合包文件已更改。请翻译更改后的整合包。'],
  versionChanged: ['번역한 뒤 Minecraft 버전이 바뀌었어요. 바뀐 모드팩을 번역해 주세요.', 'The Minecraft version changed after translation. Translate the changed modpack.', '翻訳後に Minecraft のバージョンが変わりました。変更後の Modpack を翻訳してください。', '翻译后 Minecraft 版本已更改。请翻译更改后的整合包。'],
  nothingToPublish: ['올릴 수 있는 번역 줄이 없어요. 검수에서 실패한 줄을 고쳐 주세요.', 'No translated rows can be published. Fix the failed rows in review.', '公開できる翻訳行がありません。校正で失敗した行を直してください。', '没有可发布的翻译行。请在审校中修正失败的行。'],
  localPathName: ['모드팩 이름이나 버전이 내 컴퓨터의 경로예요.', 'The modpack name or version is a local path.', 'Modpack の名前かバージョンがローカルのパスです。', '整合包名称或版本是本地路径。'],
  unnamedPack: ['모드팩 이름을 알 수 없어요. 작업 이름을 바꾼 뒤 다시 올려 주세요.', 'The modpack has no known name. Rename the job, then publish again.', 'Modpack の名前が分かりません。作業名を変更してから公開し直してください。', '无法确定整合包名称。请重命名任务后重新发布。'],
  retry: ['다시 올리기', 'Retry publishing', 'もう一度公開する', '重试发布'],
  unconfirmed: ['공개 결과를 확인하지 못했어요.', 'Publication could not be confirmed.', '公開結果を確認できませんでした。', '未能确认发布结果。'],
  notOwner: ['이 계정이 올린 게시물이 아니에요.', 'This account did not publish the post.', 'このアカウントが公開した投稿ではありません。', '该帖子不是此账号发布的。'],
  changedSince: ['게시 후 바뀐 내용 있음', 'Changed since publishing', '公開後に変更あり', '发布后有更改'],
  publishChanges: ['변경 사항 올리기', 'Publish changes', '変更を公開', '发布更改'],
  publishChangesNext: ['변경 사항 올리기…', 'Publish changes…', '変更を公開…', '发布更改…'],
  updating: ['변경 사항을 올리는 중', 'Publishing changes', '変更を公開しています', '正在发布更改'],
  publishSeparately: ['다른 게시물로 올리기', 'Publish as a separate post', '別の投稿として公開', '作为另一篇发布'],
  anonymousPost: ['익명으로 올린 게시물', 'Posted anonymously', '匿名で公開した投稿', '匿名发布的帖子'],
  accountPost: ['계정으로 올린 게시물', 'Posted with an account', 'アカウントで公開した投稿', '以账号发布的帖子'],
  checkSite: ['공개 사이트에서 확인', 'Check on the publication site', '公開先のサイトで確認', '前往发布网站确认'],
  resource: ['리소스팩', 'Resource pack', 'リソースパック', '资源包'],
  overrides: ['덮어쓰기 파일', 'Overrides', '上書きファイル', '覆盖文件'],
  bilingualResource: ['원문 병기 리소스팩', 'Bilingual resource pack', '原文併記リソースパック', '双语资源包'],
  bilingualOverrides: ['원문 병기 덮어쓰기 파일', 'Bilingual overrides', '原文併記の上書きファイル', '双语覆盖文件'],
  lock: ['번역 재사용 기록', 'Translation reuse record', '翻訳の再利用記録', '翻译复用记录'],
  noManifest: ['파일 목록 없음', 'No file list', 'ファイル一覧なし', '无文件列表'],
  openFolder: ['폴더 열기', 'Open folder', 'フォルダーを開く', '打开文件夹'],
  autoSaved: ['자동 저장했어요', 'Saved automatically', '自動保存しました', '已自动保存'],
  exported: ['내보냈어요', 'Exported', '書き出しました', '已导出'],
  refreshingExport: ['자동 저장 다시 만드는 중', 'Updating automatic save', '自動保存を更新中', '正在更新自动保存'],
  folderNotOpened: ['폴더를 열지 못했어요.', 'Could not open the folder.', 'フォルダーを開けませんでした。', '未能打开文件夹。'],
  outputs: ['결과물', 'Artifacts', '出力内容', '输出文件'],
  readingFiles: ['파일 목록 읽는 중', 'Reading file list', 'ファイル一覧を読み込み中', '正在读取文件列表'],
  required: ['필수', 'Required', '必須', '必需'],
  record: ['기록', 'Record', '記録', '记录'],
  bilingual: ['원문 병기 버전', 'Bilingual edition', '原文併記版', '双语版本'],
  perMod: ['모드별 리소스팩', 'Per-mod resource packs', 'Mod 別リソースパック', '按模组拆分的资源包'],
  plusPerMod: ['모드별 ZIP 추가', 'plus per-mod ZIPs', 'Mod 別 ZIP を追加', '另加各模组 ZIP'],
  retryFailed: ['실패한 {count}줄 다시 번역', 'Retranslate {count} failed rows', '失敗した {count} 行を再翻訳', '重新翻译失败的 {count} 行'],
  retrying: ['실패한 줄을 다시 번역하는 중', 'Retranslating failed rows', '失敗した行を再翻訳しています', '正在重新翻译失败的行'],
  fixedRows: ['고침', 'Fixed', '修正', '已修复'],
  stillFailed: ['남은 실패', 'Still failed', '残りの失敗', '仍失败'],
  stopping: ['멈추는 중', 'Stopping', '停止中', '正在停止'],
  nothingToInstall: ['넣을 수 있는 번역이 없어요. 검수에서 실패한 줄을 고쳐 주세요.', 'No translation can be installed. Fix the failed rows in review.', '導入できる翻訳がありません。校正で失敗した行を直してください。', '没有可安装的翻译。请在审校中修正失败的行。'],
  diskFull: ['디스크 공간이 모자라요. 공간을 비운 뒤 다시 시도해 주세요.', 'The disk is full. Free some space, then try again.', 'ディスクの空き容量が足りません。空きを作ってからもう一度お試しください。', '磁盘空间不足。请腾出空间后重试。'],
  cannotWrite: ['이 위치에 쓸 수 없어요. 다른 폴더를 고르거나 폴더 권한을 확인해 주세요.', 'This location cannot be written to. Choose another folder or check its permissions.', 'この場所には書き込めません。別のフォルダーを選ぶか、権限を確認してください。', '无法写入此位置。请选择其他文件夹或检查权限。'],
  badPath: ['경로가 너무 길거나 쓸 수 없는 이름이에요. 경로가 짧은 폴더를 골라 주세요.', 'The path is too long or has a name that is not allowed. Choose a folder with a shorter path.', 'パスが長すぎるか、使えない名前です。パスの短いフォルダーを選んでください。', '路径过长或包含不允许的名称。请选择路径更短的文件夹。'],
  fileInUse: ['다른 프로그램이 파일을 쓰고 있어요. 그 프로그램을 닫고 다시 시도해 주세요.', 'Another program is using the file. Close it, then try again.', '別のプログラムがファイルを使用中です。閉じてからもう一度お試しください。', '其他程序正在使用该文件。请关闭后重试。'],
  folderGone: ['폴더를 찾을 수 없어요. 폴더를 다시 골라 주세요.', 'The folder cannot be found. Choose it again.', 'フォルダーが見つかりません。もう一度選んでください。', '找不到文件夹。请重新选择。'],
  folderMoved: ['폴더가 옮겨졌거나 바뀌었어요. 폴더를 다시 골라 주세요.', 'The folder moved or was replaced. Choose it again.', 'フォルダーが移動したか置き換えられました。もう一度選んでください。', '文件夹已移动或被替换。请重新选择。'],
  insidePack: ['모드팩 폴더 안에는 내보낼 수 없어요. 다른 폴더를 골라 주세요.', 'Exports cannot go inside the modpack folder. Choose another folder.', 'Modpack のフォルダー内には書き出せません。別のフォルダーを選んでください。', '不能导出到整合包文件夹内。请选择其他文件夹。'],
} satisfies Record<string, readonly [string, string, string, string]>;

const kindWords = {
  resource_pack: 'resource',
  overrides: 'overrides',
  resource_pack_bilingual: 'bilingualResource',
  overrides_bilingual: 'bilingualOverrides',
  moru_lock: 'lock',
  mod_pack: 'perMod',
} as const satisfies Record<ExportKind, keyof typeof words>;

/** One exported file as the dialogs list it. File names are for players, so
 * the kind comes from the export. */
export type ArtifactFact = {
  path: string;
  name: string;
  kind: (typeof kindWords)[ExportKind] | null;
  size: number | undefined;
  bilingual: boolean;
  /** Players need the archives; the lock is a record for the next translation. */
  required: boolean;
};

export function artifactFacts(manifest?: ExportResult | null): ArtifactFact[] {
  return (manifest?.files ?? []).map(path => {
    const exported = manifest?.kinds?.[path];
    const kind = exported ? kindWords[exported] : null;
    return { path, name: basename(path), kind, size: manifest?.sizes?.[path],
      bilingual: kind === 'bilingualResource' || kind === 'bilingualOverrides', required: kind !== 'lock' };
  });
}

/** 「필수 · 19kB」 for an archive players need, 「기록 · 58.5kB」 for the lock. */
export function artifactAmount(file: Pick<ArtifactFact, 'required' | 'size'>, locale: Locale): string {
  const label = words[file.required ? 'required' : 'record'][index[locale]];
  return file.size == null ? label : `${label} · ${displayBytes(file.size, locale)}`;
}

/** An automatic save is not an export the person made. */
export function receiptTitle(locale: Locale, automatic: boolean, rebuilding: boolean): string {
  return words[rebuilding ? 'refreshingExport' : automatic ? 'autoSaved' : 'exported'][index[locale]];
}

/** Rows now: recounted from review once its rows are loaded, so fixes made
 * there show; before that, the run's end summary. */
export function currentCounts(rows: readonly Pick<ReviewRow, 'status'>[] | null, stats?: Pick<Stats, 'translated_entries' | 'failed_entries' | 'pending_entries'> | null) {
  if (rows) {
    const figures = reviewFigures(rows);
    return { translated_entries: figures.translated, failed_entries: figures.failed, pending_entries: figures.pending };
  }
  return stats ? { translated_entries: stats.translated_entries, failed_entries: stats.failed_entries, pending_entries: stats.pending_entries } : null;
}

/** The site a publication link opens, for a label people can read. */
export function siteHost(url: string): string {
  try { return new URL(url).host; } catch { return url; }
}

export function displayBytes(size: number, locale: Locale) {
  const unit = size < 1_000 ? 'byte' : size < 1_000_000 ? 'kilobyte' : 'megabyte';
  const divisor = unit === 'byte' ? 1 : unit === 'kilobyte' ? 1_000 : 1_000_000;
  return new Intl.NumberFormat(locale, {style: 'unit', unit, unitDisplay: 'short', maximumFractionDigits: 1}).format(size / divisor);
}

type PublicationCopy = Record<keyof typeof words, string>;
export function publicationCopy(locale: Locale): PublicationCopy {
  const column = index[locale];
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[column]])) as PublicationCopy;
}

/** Unsupported source files a publication leaves out; older receipts have no count. */
export function exclusionNote(locale: Locale, receipt?: Publication | null, run?: Pick<RunResult, 'unsupported_files'> | null) {
  const count = receipt ? receipt.excluded_source_files : run?.unsupported_files.length;
  return count == null ? null : words.excludedFiles[index[locale]].replace('{count}', count.toLocaleString(locale));
}

/** Rows a publication leaves in the source language. Older receipts have no
 * count because publishing then required every row to be finished. */
export function withheldNote(locale: Locale, receipt?: Publication | null, stats?: Pick<Stats, 'failed_entries' | 'pending_entries'> | null) {
  const count = receipt ? receipt.withheld_rows : stats && stats.failed_entries + stats.pending_entries;
  return count ? words.withheld[index[locale]].replace('{count}', count.toLocaleString(locale)) : null;
}

/** 「모드별 N개 · 건너뜀 M개」 for a publication that shared mod packs, or
 * that they are still uploading. */
export function modShareNote(locale: Locale, receipt?: Publication | null) {
  if (receipt?.sharing) return words.modsSharing[index[locale]];
  const mods = receipt?.mods;
  if (!mods) return null;
  const n = (value: number) => value.toLocaleString(locale);
  const parts = [words.modsShared[index[locale]].replace('{shared}', n(mods.shared)).replace('{skipped}', n(mods.skipped))];
  if (mods.failed) parts.push(words.modsFailed[index[locale]].replace('{failed}', n(mods.failed)));
  if (mods.unknown) parts.push(words.modsUnknown[index[locale]].replace('{unknown}', n(mods.unknown)));
  return parts.join(' · ');
}

const refusals = [
  [/only (?:a )?completed job/i, 'notCompleted'],
  [/source files or keys changed|source changed since translation|job or its source changed/, 'sourceChanged'],
  [/no translated rows can be delivered|no installable translations/, 'nothingToPublish'],
  [/not a local path/, 'localPathName'],
  [/does not have a usable name/, 'unnamedPack'],
  [/register the pack: HTTP 403/, 'notOwner'],
  [/may already have registered this update/, 'unconfirmed'],
] as const satisfies readonly (readonly [RegExp, keyof typeof words])[];

/** What stops an export or an apply as a whole. A file's cause ends the message that names it. */
const problems = [
  [/no installable translations/, 'nothingToInstall'],
  [/Minecraft version has changed/, 'versionChanged'],
  [/: disk full$/, 'diskFull'],
  [/: name too long or not allowed$/, 'badPath'],
  [/: in use by another program$/, 'fileInUse'],
  // A server's answer may end like these two: the path before them tells a file's apart.
  [/(?:^(?:\/|\\\\|[A-Z]:\\).*|\.\w+): (?:access denied|read-only location)$/i, 'cannotWrite'],
  [/^(?:\/|\\\\|[A-Z]:\\).*: not found$/i, 'folderGone'],
  [/folder moved or (?:was replaced|now points somewhere else)/, 'folderMoved'],
  [/output directory outside the source modpack/, 'insidePack'],
] as const satisfies readonly (readonly [RegExp, keyof typeof words])[];

/** Why an export or an apply failed and what to do, for a `Notice`'s `cause`; the raw text, which names
 * the file, stays in the error details. */
export function deliveryProblem(locale: Locale, detail?: string | null): string | null {
  const known = detail ? problems.find(([pattern]) => pattern.test(detail)) : undefined;
  return known ? words[known[1]][index[locale]] : null;
}

/** The cause of a known local refusal; the raw text stays in the error details. */
export function publishRefusal(locale: Locale, detail?: string | null): string | null {
  const known = detail ? refusals.find(([pattern]) => pattern.test(detail)) : undefined;
  return known ? words[known[1]][index[locale]] : deliveryProblem(locale, detail);
}

/** Save only answers that pass validation; the rest stay failed for another try. */
export function passingRows(preview: ReviewPreview): RowId[] {
  return preview.changes.filter(change => !blocked(change)).map(change => change.id);
}

/** A row that leaves the failed state is saved as a reviewed translation. */
export function retriedStats(stats: Stats, failed: number): Stats {
  const fixed = Math.max(0, stats.failed_entries - failed);
  return { ...stats, failed_entries: failed, translated_entries: stats.translated_entries + fixed };
}

/** Whether reviewed changes can go to the same post: the site lets an account
 * change its own post and an anonymous upload change the anonymous one. */
export function updateOffer(publication: Publication | null | undefined, signedIn: boolean) {
  if (!publication?.changed) return null;
  if (publication.anonymous === !signedIn) return 'update';
  return publication.anonymous ? 'anonymousPost' : 'accountPost';
}

type PublicationJob = Pick<Job, 'state' | 'is_example' | 'is_mock' | 'is_map' | 'publication' | 'publication_pending'>;

export function publicationStage(job: PublicationJob, origin: string | null, failed: boolean) {
  if (job.state !== 'completed' || job.is_example || job.is_mock || job.is_map) return 'ineligible';
  if (job.publication) return job.publication.changed && origin ? 'changed' : 'published';
  if (job.publication_pending) return 'unconfirmed';
  if (!origin) return 'unavailable';
  return failed ? 'failed' : 'ready';
}
