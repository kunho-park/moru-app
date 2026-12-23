import type { Locale } from './ipc';

const words = {
  find_packs: ['모드팩 찾기', 'Find modpacks', 'Modpack を探す', '查找整合包'],
  attach_pack: ['모드팩 붙이기', 'Attach modpack', 'Modpack を添付', '添加整合包'],
  check_pack: ['모드팩 확인', 'Check modpack', 'Modpack を確認', '检查整合包'],
  find_existing: ['moru.gg 번역 찾기', 'Look on moru.gg', 'moru.gg で探す', '在 moru.gg 查找'],
  estimate: ['비용 추정', 'Estimate cost', '費用の見積もり', '估算费用'],
  start_translation: ['번역 시작', 'Start translation', '翻訳を開始', '开始翻译'],
  pause: ['일시정지', 'Pause', '一時停止', '暂停'],
  resume: ['이어서 번역', 'Resume translation', '翻訳を再開', '继续翻译'],
  stop: ['작업 그만두기', 'Stop job', '作業を中止', '停止任务'],
  translation_status: ['진행 상황', 'Progress', '進行状況', '进度'],
  list_rows: ['줄 보기', 'Read rows', '行を表示', '查看行'],
  propose_edits: ['고치기 제안', 'Propose edits', '修正を提案', '建议修改'],
  propose_replace: ['바꾸기 제안', 'Propose replacement', '置換を提案', '建议替换'],
  retranslate_rows: ['다시 번역', 'Retranslate', '再翻訳', '重新翻译'],
  ai_review: ['AI 검수', 'AI review', 'AI 校正', 'AI 审校'],
  glossary_terms: ['용어집 보기', 'Read glossary', '用語集を表示', '查看术语表'],
  add_term: ['용어 추가', 'Add term', '用語を追加', '添加术语'],
  open_window: ['창 열기', 'Open window', 'ウィンドウを開く', '打开窗口'],
  apply_to_instance: ['인스턴스에 바로 적용', 'Apply to instance', 'インスタンスに直接適用', '直接应用到实例'],
  undo_apply: ['적용 되돌리기', 'Undo apply', '適用を元に戻す', '撤销应用'],
  export: ['내보내기', 'Export', '書き出し', '导出'],
  publish: ['올리기', 'Publish', '公開', '发布'],
  ask_person: ['질문', 'Question', '質問', '提问'],
  tool: ['도구', 'Tool', 'ツール', '工具'],
  statusRunning: ['진행 중', 'Running', '実行中', '进行中'],
  statusDone: ['완료', 'Done', '完了', '完成'],
  statusDeclined: ['취소함', 'Cancelled', 'キャンセル', '已取消'],
  statusFailed: ['실패', 'Failed', '失敗', '失败'],
  statusRefused: ['실행 안 함', 'Not run', '実行しない', '未执行'],
  packs: ['모드팩 {n}', 'Modpacks: {n}', 'Modpack {n}', '整合包 {n}'],
  lines: ['{n}줄', '{n} {n|line|lines}', '{n} 行', '{n} 行'],
  left: ['남은 {n}줄', '{n} left', '残り {n} 行', '剩余 {n} 行'],
  proposed: ['제안 {n}줄', 'Proposed: {n}', '提案 {n} 行', '建议 {n} 行'],
  terms: ['용어 {n}', 'Terms: {n}', '用語 {n}', '术语 {n}'],
  notOnSite: ['{site}에 없음', 'Not on {site}', '{site} になし', '{site} 上没有'],
  skip: ['건너뛰기', 'Skip', 'スキップ', '跳过'],
  skipped: ['건너뜀', 'Skipped', 'スキップ済み', '已跳过'],
  answer: ['답', 'Answer', '回答', '回答'],
  statusCancelled: ['중단됨', 'Stopped', '中断', '已中止'],
  stoppedLeft: ['다른 대화로 옮김', 'Moved to another conversation', '別の会話に移動', '已切换到其他对话'],
  pack_contents: ['모드팩 내용', 'Pack contents', 'Modpack の内容', '整合包内容'],
  leave_out: ['번역할 부분 고르기', 'Choose what to translate', '翻訳する部分を選ぶ', '选择翻译范围'],
  mods: ['모드 {n}', 'Mods: {n}', 'Mod {n}', '模组 {n}'],
  stoppedPack: ['모드팩·언어가 바뀜', 'Pack or languages changed', 'Modpack・言語が変更', '整合包或语言已更改'],
} satisfies Record<string, readonly [string, string, string, string]>;

export type ChatWord = keyof typeof words;
const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;

export function chatCopy(locale: Locale): Record<ChatWord, string> {
  const at = index[locale] ?? 0;
  return Object.fromEntries(Object.entries(words).map(([key, value]) => [key, value[at]])) as Record<ChatWord, string>;
}
