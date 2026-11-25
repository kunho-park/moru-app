import type { Locale } from './ipc';

const words = {
  history: ['이전 단계', 'Previous steps', 'これまでの手順', '此前步骤'],
  reviewing: ['검수 중', 'In review', '校正中', '审校中'],
  ai: ['AI 검수', 'AI review', 'AI 校正', 'AI 审校'],
  inspect: ['문제 줄 검수하기', 'Review problem rows', '問題のある行を確認', '审校问题行'],
  inspecting: ['문제 줄 검수 중', 'Reviewing problem rows', '問題のある行を校正中', '正在审校问题行'],
  issues: ['문제 줄', 'Problem rows', '問題のある行', '问题行'],
  noIssues: ['검수할 문제 줄 없음', 'No problem rows to review', '校正対象の行はありません', '没有需要审校的问题行'],
  noEligible: ['선택한 줄에 실패·경고가 없어요.', 'No failed or warning rows in the selection.', '選択した行に失敗・警告はありません。', '所选行中没有失败或警告。'],
  candidates: ['검수할 줄', 'Rows to review', '校正する行', '待审校行'],
  findings: ['제안', 'Suggestions', '提案', '建议'],
  unchanged: ['변경 없음', 'Unchanged', '変更なし', '无更改'],
  format: ['자리표시자 · 서식 코드', 'Placeholders & formatting', 'プレースホルダー・書式', '占位符与格式'],
  terminology: ['용어 불일치', 'Terminology', '用語の不一致', '术语不一致'],
  style: ['말투 · 문체', 'Tone & register', '口調・文体', '语气与文体'],
  translation: ['번역 내용', 'Translation', '訳文の内容', '译文内容'],
  applyAll: ['모두 적용', 'Apply all', 'すべて適用', '全部应用'],
  choose: ['골라서 적용', 'Choose suggestions', '選んで適用', '选择建议'],
  edited: ['고친 것', 'Edited', '修正済み', '已修改'],
  terms: ['용어 바꾸기', 'Replace term', '用語を置換', '替换术语'],
  glossary: ['작업 용어집', 'Job glossary', '作業の用語集', '任务术语表'],
  searchTerms: ['용어 찾기', 'Find term', '用語を検索', '搜索术语'],
  noTerms: ['일치하는 작업 용어 없음', 'No matching job terms', '一致する用語なし', '没有匹配的任务术语'],
  pickTerm: ['기준 용어 선택', 'Choose canonical term', '基準用語を選択', '选择标准术语'],
  allTranslations: ['번역 전체', 'All translations', 'すべての訳文', '全部译文'],
  unify: ['표기 통일', 'Unify names', '表記統一', '统一译名'],
  keep: ['그대로', 'Keep', 'そのまま', '保持原样'],
  noNames: ['표기 차이 없음', 'No inconsistent names', '表記ゆれなし', '没有不一致的译名'],
  blocked: ['적용 불가', 'Blocked', '適用不可', '无法应用'],
  find: ['찾기', 'Find', '検索', '查找'], replace: ['바꾸기', 'Replace', '置換', '替换'],
  occurrences: ['일치', 'Matches', '一致', '匹配'],
  more: ['더 보기', 'Show more', 'もっと見る', '查看更多'],
  rows: ['줄', 'rows', '行', '行'],
  shortcuts: ['Space 선택 · Shift+클릭 범위 · Ctrl+A 모두', 'Space select · Shift+click range · Ctrl+A all', 'Space 選択 · Shift+クリック 範囲 · Ctrl+A すべて', '空格选择 · Shift+点击范围 · Ctrl+A 全选'],
  recent: ['최근 변경', 'Last change', '直近の変更', '最近更改'],
  elapsed: ['소요 시간', 'Elapsed', '所要時間', '用时'],
  modelRows: ['선택한 줄의 원문·번역을 이 모델로 보내요.', 'Send these source strings and translations to this model.', '対象行の原文と訳文をこのモデルに送ります。', '将这些行的原文和译文发送给此模型。'],
  prepare: ['변경 확인', 'Check changes', '変更を確認', '检查更改'],
  missing: ['번역문 없음', 'Missing translation', '訳文なし', '缺少译文'],
  length: ['원문 대비 길이', 'Length relative to source', '原文に対する長さ', '相对原文长度'],
  placeholder: ['자리표시자', 'Placeholder', 'プレースホルダー', '占位符'],
  codes: ['서식 코드', 'Format codes', '書式コード', '格式代码'],
  dropped: ['빠짐', 'missing', '欠落', '缺失'],
  extra: ['추가됨', 'extra', '余分', '多出'],
} satisfies Record<string, readonly [string, string, string, string]>;
export type ReviewCopy = Record<keyof typeof words, string>;
const columns: Record<Locale, number> = {ko: 0, en: 1, ja: 2, 'zh-CN': 3};
export function reviewCopy(locale: Locale) {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[columns[locale]]])) as ReviewCopy;
}

export function isReviewRequest(text: string): boolean {
  return /^(?:\/?AI\s*검수|검수\s*대신\s*해\s*줘|review (?:this translation|for me)|翻訳をチェックして|帮我审校)[.!?。！]?$/iu.test(text.trim());
}
