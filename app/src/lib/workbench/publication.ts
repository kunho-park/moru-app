import { basename, type ExportResult, type Job, type Locale, type Publication, type RunResult } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  share: ['번역 공유', 'Share translation', '翻訳を共有', '分享翻译'],
  prepare: ['올리기…', 'Publish…', '公開する…', '发布…'],
  shareOnMoru: ['모루에 공개…', 'Publish to moru…', 'moru に公開する…', '发布到 moru…'],
  reviewUpload: ['공개 확인', 'Publication details', '公開の詳細', '发布详情'],
  published: ['번역을 올렸어요', 'Translation published', '翻訳を公開しました', '翻译已发布'],
  viewReceipt: ['공개 링크 보기', 'View publication link', '公開リンクを見る', '查看发布链接'],
  openPublication: ['브라우저에서 보기', 'Open in browser', 'ブラウザーで見る', '在浏览器中打开'],
  opening: ['브라우저 여는 중', 'Opening browser', 'ブラウザーを開いています', '正在打开浏览器'],
  consent: ['지원하는 파일의 검증된 번역과 모드팩 정보만 공개해요. 다시 번역할 필요는 없어요.', 'Only checked translations of supported files and modpack details are published. No retranslation is needed.', '対応ファイルの検証済み翻訳と Modpack の情報だけを公開します。再翻訳は不要です。', '只发布受支持文件中已验证的翻译和整合包信息，无需重新翻译。'],
  excludedFiles: ['제외한 미지원 원본 파일: {count}개', 'Unsupported source files excluded: {count}', '除外した非対応の元ファイル：{count} 件', '已排除的不受支持源文件：{count} 个'],
  exclusionsNotRecorded: ['제외한 파일 수는 기록되지 않았어요.', 'The excluded file count was not recorded.', '除外したファイル数は記録されていません。', '未记录排除的文件数。'],
  account: ['Discord 계정 (선택)', 'Discord account (optional)', 'Discord アカウント（任意）', 'Discord 账号（可选）'],
  submit: ['번역 공개하기', 'Publish translation', '翻訳を公開する', '发布翻译'],
  uploading: ['번역을 올리는 중', 'Publishing translation', '翻訳を公開しています', '正在发布翻译'],
  failed: ['번역을 올리지 못했어요.', 'Could not publish the translation.', '翻訳を公開できませんでした。', '未能发布翻译。'],
  retry: ['다시 올리기', 'Retry publishing', 'もう一度公開する', '重试发布'],
  unconfirmed: ['공개 결과를 확인하지 못했어요.', 'Publication could not be confirmed.', '公開結果を確認できませんでした。', '未能确认发布结果。'],
  noRetry: ['중복 공개를 막기 위해 다시 올릴 수 없어요.', 'Another upload is blocked to prevent duplicates.', '重複を防ぐため、再アップロードはできません。', '为防止重复发布，不能再次上传。'],
  checkSite: ['공개 사이트에서 확인', 'Check on the publication site', '公開先のサイトで確認', '前往发布网站确认'],
  resource: ['리소스팩', 'Resource pack', 'リソースパック', '资源包'],
  overrides: ['덮어쓰기 파일', 'Overrides', '上書きファイル', '覆盖文件'],
  bilingualResource: ['원문 병기 리소스팩', 'Bilingual resource pack', '原文併記リソースパック', '双语资源包'],
  bilingualOverrides: ['원문 병기 덮어쓰기 파일', 'Bilingual overrides', '原文併記の上書きファイル', '双语覆盖文件'],
  lock: ['번역 재사용 기록', 'Translation reuse record', '翻訳の再利用記録', '翻译复用记录'],
  paired: ['리소스팩과 덮어쓰기 파일은 같은 버전끼리 함께 적용해요.', 'Apply the resource pack and overrides together, using the same variant.', 'リソースパックと上書きファイルは同じ版のものを一緒に適用してください。', '请同时应用同一版本的资源包和覆盖文件。'],
  chooseOnExport: ['내보낼 때 폴더를 골라요.', 'Choose a folder when exporting.', '書き出すときにフォルダーを選びます。', '导出时选择文件夹。'],
  noManifest: ['이 작업의 파일 목록을 아직 불러오지 못했어요.', 'The file list for this job is not available yet.', 'この作業のファイル一覧はまだ取得できていません。', '此任务的文件列表暂不可用。'],
  openFolder: ['폴더 열기', 'Open folder', 'フォルダーを開く', '打开文件夹'],
  saved: ['내보내기를 마쳤어요', 'Export complete', '書き出しが完了しました', '导出完成'],
  folderNotOpened: ['파일은 저장했지만 폴더를 열지 못했어요.', 'The files were saved, but the folder could not be opened.', 'ファイルは保存しましたが、フォルダーを開けませんでした。', '文件已保存，但未能打开文件夹。'],
  outputs: ['결과물', 'Artifacts', '出力内容', '输出文件'],
  readingFiles: ['파일 목록을 읽고 있어요.', 'Reading file list…', 'ファイル一覧を読み込んでいます。', '正在读取文件列表。'],
  required: ['필수', 'Required', '必須', '必需'],
  withLock: ['다음 번역에서 이전 결과를 재사용할 때 필요해요.', 'Keep this record to reuse the translations next time.', '次回の翻訳で結果を再利用するための記録です。', '保留此记录以便下次复用翻译。'],
  bilingual: ['원문 병기 버전', 'Bilingual edition', '原文併記版', '双语版本'],
  withOriginal: ['번역한 이름에 원문도 함께 표시해요.', 'Show original names alongside their translations.', '翻訳名に原文も併記します。', '在译名旁同时显示原文。'],
  perMod: ['모드별 리소스팩', 'Per-mod resource packs', 'Mod 別リソースパック', '按模组拆分的资源包'],
  splitResources: ['리소스팩에 들어 있는 네임스페이스마다 ZIP 파일을 하나씩 만들어요.', 'Create one ZIP for each namespace in the resource pack.', 'リソースパック内の名前空間ごとに ZIP を作成します。', '为资源包中的每个命名空间创建一个 ZIP。'],
  plusPerMod: ['모드별 ZIP 추가', 'plus per-mod ZIPs', 'Mod 別 ZIP を追加', '另加各模组 ZIP'],
} satisfies Record<string, readonly [string, string, string, string]>;

const kinds = {
  'resource_pack.zip': 'resource',
  'overrides.zip': 'overrides',
  'resource_pack_bilingual.zip': 'bilingualResource',
  'overrides_bilingual.zip': 'bilingualOverrides',
  'moru.lock': 'lock',
} as const;

export function artifactFacts(manifest?: ExportResult | null) {
  return (manifest?.files ?? []).map(path => {
    const name = basename(path);
    const kind = Object.hasOwn(kinds, name) ? kinds[name as keyof typeof kinds] : null;
    return { path, name, kind, size: manifest?.sizes?.[path],
      bilingual: kind === 'bilingualResource' || kind === 'bilingualOverrides' };
  });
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

export function exclusionNote(locale: Locale, receipt?: Publication | null, run?: Pick<RunResult, 'unsupported_files'> | null) {
  const count = receipt ? receipt.excluded_source_files : run?.unsupported_files.length;
  if (count == null) return receipt ? words.exclusionsNotRecorded[index[locale]] : null;
  return words.excludedFiles[index[locale]].replace('{count}', count.toLocaleString(locale));
}

type PublicationJob = Pick<Job, 'state' | 'is_example' | 'is_mock' | 'publication' | 'publication_pending'>;

export function publicationStage(job: PublicationJob, origin: string | null, failed: boolean) {
  if (job.state !== 'completed' || job.is_example || job.is_mock) return 'ineligible';
  if (job.publication) return 'published';
  if (job.publication_pending) return 'unconfirmed';
  if (!origin) return 'unavailable';
  return failed ? 'failed' : 'ready';
}
