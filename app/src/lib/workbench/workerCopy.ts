import type { Locale } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
const words = {
  activity: ['번역 작업자', 'Translation workers', '翻訳ワーカー', '翻译任务'],
  progress: ['진행', 'Progress', '進捗', '进度'],
  preflight: ['번역 준비', 'Translation setup', '翻訳の準備', '翻译准备'],
  reusable: ['재사용할 번역', 'Reusable translations', '再利用できる訳文', '可复用译文'],
  active: ['응답 대기', 'Awaiting reply', '応答待ち', '等待回复'],
  success: ['응답 완료', 'Returned', '応答済み', '已回复'],
  partial: ['일부 응답', 'Partial reply', '一部応答', '部分回复'],
  error: ['요청 실패', 'Request failed', 'リクエスト失敗', '请求失败'],
  cancelled: ['취소됨', 'Cancelled', 'キャンセル済み', '已取消'],
  interrupted: ['응답 없이 종료', 'Ended without reply', '応答なしで終了', '结束时未收到回复'],
  paused: ['일시정지', 'Paused', '一時停止中', '已暂停'],
  translate: ['번역', 'Translate', '翻訳', '翻译'],
  missing: ['누락된 문구 번역', 'Translate missing strings', '欠落した文字列を翻訳', '补译缺失文本'],
  refine: ['번역 수정', 'Revise translation', '翻訳を修正', '修订译文'],
  unchanged: ['원문 그대로인 문구 재번역', 'Retry unchanged strings', '未翻訳の文字列を再翻訳', '重译未变更文本'],
  validation: ['응답 검증 실패', 'Reply failed validation', '応答の検証に失敗', '回复校验失败'],
  quota: ['모델 사용 한도', 'Provider limit reached', 'モデルの利用上限', '已达到模型使用限额'],
  transport: ['모델 연결 실패', 'Provider connection failed', 'モデル接続失敗', '模型连接失败'],
  output: ['응답 형식 오류', 'Invalid reply format', '応答形式エラー', '回复格式错误'],
  assignments: ['보낸 원문 · 미리보기', 'Source preview', '送信した原文のプレビュー', '已发送原文预览'],
  replies: ['받은 응답 · 미리보기', 'Reply preview', '受け取った応答のプレビュー', '收到的回复预览'],
  noTranslation: ['번역문 없음', 'No translation returned', '訳文なし', '未返回译文'],
  noRequests: ['모델 요청 없음', 'No model requests', 'モデルリクエストなし', '暂无模型请求'],
  waiting: ['작업 배정 대기', 'Waiting for assignments', '割り当て待ち', '等待分配任务'],
  older: ['이전 요청 생략', 'Earlier requests omitted', '以前のリクエストを省略', '已省略更早的请求'],
  current: ['작업 중', 'In flight', '実行中', '进行中'],
  request: ['요청', 'Request', 'リクエスト', '请求'],
  seconds: ['초', 's', '秒', '秒'],
} satisfies Record<string, readonly [string, string, string, string]>;

export function workerCopy(locale: Locale) {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as Record<keyof typeof words, string>;
}
