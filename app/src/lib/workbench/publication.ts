import type { Job, Locale } from './ipc';

const index: Record<Locale, number> = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 };
const words = {
  share: ['번역 공유', 'Share translation', '翻訳を共有', '分享翻译'],
  prepare: ['올리기…', 'Publish…', '公開する…', '发布…'],
  shareOnMoru: ['모루에 공개…', 'Publish to moru…', 'moru に公開する…', '发布到 moru…'],
  reviewUpload: ['공개 확인', 'Publication details', '公開の詳細', '发布详情'],
  published: ['번역을 올렸어요', 'Translation published', '翻訳を公開しました', '翻译已发布'],
  viewReceipt: ['공개 링크 보기', 'View publication link', '公開リンクを見る', '查看发布链接'],
  openPublication: ['브라우저에서 보기', 'Open in browser', 'ブラウザーで見る', '在浏览器中打开'],
  opening: ['브라우저 여는 중', 'Opening browser', 'ブラウザーを開いています', '正在打开浏览器'],
  consent: ['번역 파일과 모드팩 정보를 이 사이트에 공개해요.', 'Publish the translation files and modpack details to this site.', '翻訳ファイルと Modpack の情報をこのサイトで公開します。', '将翻译文件和整合包信息发布到此网站。'],
  account: ['Discord 계정 (선택)', 'Discord account (optional)', 'Discord アカウント（任意）', 'Discord 账号（可选）'],
  submit: ['번역 공개하기', 'Publish translation', '翻訳を公開する', '发布翻译'],
  uploading: ['번역을 올리는 중', 'Publishing translation', '翻訳を公開しています', '正在发布翻译'],
  failed: ['번역을 올리지 못했어요.', 'Could not publish the translation.', '翻訳を公開できませんでした。', '未能发布翻译。'],
  retry: ['다시 올리기', 'Retry publishing', 'もう一度公開する', '重试发布'],
  unconfirmed: ['공개 결과를 확인하지 못했어요.', 'Publication could not be confirmed.', '公開結果を確認できませんでした。', '未能确认发布结果。'],
  noRetry: ['중복 공개를 막기 위해 다시 올릴 수 없어요.', 'Another upload is blocked to prevent duplicates.', '重複を防ぐため、再アップロードはできません。', '为防止重复发布，不能再次上传。'],
  checkSite: ['공개 사이트에서 확인', 'Check on the publication site', '公開先のサイトで確認', '前往发布网站确认'],
} satisfies Record<string, readonly [string, string, string, string]>;

type PublicationCopy = Record<keyof typeof words, string>;
export function publicationCopy(locale: Locale): PublicationCopy {
  const column = index[locale];
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[column]])) as PublicationCopy;
}

type PublicationJob = Pick<Job, 'state' | 'is_example' | 'is_mock' | 'publication' | 'publication_pending'>;

export function publicationStage(job: PublicationJob, origin: string | null, failed: boolean) {
  if (job.state !== 'completed' || job.is_example || job.is_mock) return 'ineligible';
  if (job.publication) return 'published';
  if (job.publication_pending) return 'unconfirmed';
  if (!origin) return 'unavailable';
  return failed ? 'failed' : 'ready';
}
