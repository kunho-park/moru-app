import type { Locale, PrepPhase } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
const words = {
  activity: ['번역 작업자', 'Translation workers', '翻訳ワーカー', '翻译任务'],
  progress: ['진행', 'Progress', '進捗', '进度'],
  preflight: ['번역 준비', 'Translation setup', '翻訳の準備', '翻译准备'],
  scan: ['모드팩 파일 확인 중', 'Reading modpack files', 'Modpack ファイルを確認中', '正在检查整合包文件'],
  model: ['모델 연결 확인 중', 'Checking the model connection', 'モデル接続を確認中', '正在检查模型连接'],
  approval: ['시작 확인 대기', 'Awaiting your confirmation', '開始の確認待ち', '等待开始确认'],
  glossary: ['용어집 준비 중', 'Preparing the glossary', '用語集を準備中', '正在准备用语表'],
  previous: ['이전 번역 가져오기', 'Taking the previous translation', '前の翻訳を取り込み中', '正在导入上一版译文'],
  memory: ['번역 메모리 준비 중', 'Opening translation memory', '翻訳メモリを準備中', '正在准备翻译记忆'],
  classify: ['기존 번역·미번역 문구 분류 중', 'Checking existing and missing translations', '既存の訳と未翻訳文を分類中', '正在分类已有和待译文本'],
  graph: ['이름·퀘스트 연결 확인 중', 'Linking names and related text', '名称と関連文を照合中', '正在关联名称和相关文本'],
  terms: ['용어 정하기', 'Settle terms', '用語を決める', '确定术语'],
  rules: ['이름 표기 통일', 'Unify recurring names', '名前の表記を統一', '统一名称写法'],
  batches: ['번역 묶음 준비 중', 'Preparing translation batches', '翻訳バッチを準備中', '正在准备翻译批次'],
  validate: ['번역 결과 검증 중', 'Validating translations', '翻訳結果を検証中', '正在校验译文'],
  export: ['번역 파일 저장 중', 'Saving translation files', '翻訳ファイルを保存中', '正在保存译文文件'],
  publish: ['모루에 번역 공개 중', 'Publishing to moru', 'moru に翻訳を公開中', '正在发布到 moru'],
  pausing: ['일시정지 중', 'Pausing', '一時停止中', '正在暂停'],
  stopping: ['작업 중지 중', 'Stopping', '中止中', '正在停止'],
  budgetWait: ['예산 대기', 'Waiting for budget', '予算待ち', '等待预算'],
  submitWait: ['제출 대기', 'Waiting to submit', '送信待ち', '等待提交'],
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
  credit: ['크레딧 부족', 'Out of credit', 'クレジット不足', '余额不足'],
  account_refused: ['모델 계정 확인 필요', 'Model account needs attention', 'モデルのアカウントを確認', '需要检查模型账户'],
  budget: ['예산 도달', 'Budget reached', '予算に到達', '已达预算'],
  transport: ['모델 연결 실패', 'Provider connection failed', 'モデル接続失敗', '模型连接失败'],
  output: ['응답 형식 오류', 'Invalid reply format', '応答形式エラー', '回复格式错误'],
  assignments: ['보낸 원문 · 미리보기', 'Source preview', '送信した原文のプレビュー', '已发送原文预览'],
  replies: ['받은 응답 · 미리보기', 'Reply preview', '受け取った応答のプレビュー', '收到的回复预览'],
  noTranslation: ['번역문 없음', 'No translation returned', '訳文なし', '未返回译文'],
  noRequests: ['모델 요청 없음', 'No model requests', 'モデルリクエストなし', '暂无模型请求'],
  waiting: ['작업 배정 대기', 'Waiting for assignments', '割り当て待ち', '等待分配任务'],
  older: ['이전 요청 생략', 'Earlier requests omitted', '以前のリクエストを省略', '已省略更早的请求'],
  retained: ['보관 중', 'Retained', '保持中', '已保留'],
  memoryHits: ['번역 메모리 재사용', 'Memory hits', '翻訳メモリ再利用', '翻译记忆复用'],
  translationTime: ['번역 소요 시간', 'Translation time', '翻訳の所要時間', '翻译用时'],
  current: ['작업 중', 'In flight', '実行中', '进行中'],
  request: ['요청', 'Request', 'リクエスト', '请求'],
} satisfies Record<string, readonly [string, string, string, string]>;

export function workerCopy(locale: Locale) {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as Record<keyof typeof words, string>;
}

const finished = {
  scan: ['모드팩 파일 확인함', 'Read modpack files', 'Modpack ファイルを確認済み', '已检查整合包文件'],
  model: ['모델 연결 확인함', 'Checked the model connection', 'モデル接続を確認済み', '已检查模型连接'],
  approval: ['시작 확인됨', 'Confirmed', '開始を確認済み', '已确认开始'],
  glossary: ['용어집 준비됨', 'Prepared the glossary', '用語集を準備済み', '已准备用语表'],
  previous: ['이전 번역 가져옴', 'Took the previous translation', '前の翻訳を取り込み済み', '已导入上一版译文'],
  memory: ['번역 메모리 준비됨', 'Opened translation memory', '翻訳メモリを準備済み', '已准备翻译记忆'],
  classify: ['기존 번역·미번역 문구 분류함', 'Checked existing and missing translations', '既存の訳と未翻訳文を分類済み', '已分类已有和待译文本'],
  graph: ['이름·퀘스트 연결 확인함', 'Linked names and related text', '名称と関連文を照合済み', '已关联名称和相关文本'],
  terms: ['용어 정함', 'Settled terms', '用語を決定済み', '已确定术语'],
  rules: ['이름 표기 통일함', 'Unified recurring names', '名前の表記を統一済み', '已统一名称写法'],
  batches: ['번역 묶음 준비됨', 'Prepared translation batches', '翻訳バッチを準備済み', '已准备翻译批次'],
  validate: ['번역 결과 검증함', 'Validated translations', '翻訳結果を検証済み', '已校验译文'],
  export: ['번역 파일 저장함', 'Saved translation files', '翻訳ファイルを保存済み', '已保存译文文件'],
  publish: ['모루에 번역 공개함', 'Published to moru', 'moru に翻訳を公開済み', '已发布到 moru'],
} satisfies Record<PrepPhase, readonly [string, string, string, string]>;

/** Names for preparation steps that are over. */
export function finishedCopy(locale: Locale) {
  return Object.fromEntries(Object.entries(finished).map(([phase, values]) => [phase, values[index[locale]]])) as Record<PrepPhase, string>;
}
