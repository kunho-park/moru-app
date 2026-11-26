import type { Locale } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
const words = {
  conversation: ['용어 대화', 'Term conversation', '用語の会話', '术语对话'],
  agent: ['용어 담당', 'Terminologist', '用語担当', '术语专员'],
  checker: ['검사', 'Checker', '検査', '检查'],
  channel: ['#용어', '#terms', '#用語', '#术语'],
  duplicate: ['같은 원문 다른 번역', 'Same text, different translations', '同じ原文に別の訳', '同一原文译法不同'],
  unresolved: ['정하지 않은 용어', 'Undecided term', '未決定の用語', '未确定的术语'],
  violation: ['용어집과 다름', 'Differs from the glossary', '用語集と不一致', '与术语表不符'],
  renderings: ['나온 번역', 'Translations seen', '出てきた訳', '出现的译法'],
  keepSource: ['원문 유지', 'Keep source', '原文のまま', '保留原文'],
  ledger: ['장부 {n}판', 'Ledger v{n}', '台帳 第{n}版', '台账第 {n} 版'],
  rows: ['{n}줄', '{n} lines', '{n} 行', '{n} 行'],
  curated: ['용어 {n}개 정함', 'Settled {n} terms', '用語を {n} 件決定', '已确定 {n} 个术语'],
  questions: ['질문', 'Questions', '質問', '提问'],
  answers: ['답', 'Answers', '回答', '回答'],
  answered: ['답함', 'Answered', '回答済み', '已回答'],
  waiting: ['답 기다림', 'Awaiting answer', '回答待ち', '等待回答'],
  unanswered: ['답 없음', 'No answer', '回答なし', '未回答'],
  waitingQuestions: ['답 기다리는 질문', 'Questions awaiting an answer', '回答待ちの質問', '等待回答的提问'],
  unansweredQuestions: ['답 없는 질문', 'Unanswered questions', '回答のない質問', '未回答的提问'],
  asking: ['질문 중', 'Asking', '質問中', '提问中'],
  quiet: ['아직 질문 없음', 'No questions yet', 'まだ質問なし', '暂无提问'],
  empty: ['용어 대화 없음', 'No term conversation', '用語の会話なし', '暂无术语对话'],
  earlier: ['이전 메시지 더 보기', 'Show earlier messages', '以前のメッセージを表示', '显示更早的消息'],
  loading: ['용어 대화 읽는 중', 'Reading the term conversation', '用語の会話を読み込み中', '正在读取术语对话'],
  error: ['용어 대화를 읽지 못했어요.', 'Could not read the term conversation.', '用語の会話を読み込めませんでした。', '无法读取术语对话。'],
  candidates: ['moru.gg 후보 {n}개', '{n} moru.gg candidates', 'moru.gg の候補 {n} 件', 'moru.gg 候选 {n} 个'],
  proposals: ['용어 제안 {n}개', 'Term proposals {n}', '用語の提案 {n} 件', '术语提议 {n} 个'],
  accepted: ['받아들임 {n}', 'Accepted {n}', '採用 {n}', '已采纳 {n}'],
  toSend: ['보내기 대기', 'Waiting to send', '送信待ち', '等待发送'],
  toSendCount: ['대기 {n}', 'Waiting {n}', '送信待ち {n}', '等待 {n}'],
} satisfies Record<string, readonly [string, string, string, string]>;

export type TermText = Record<keyof typeof words, string>;

export function termCopy(locale: Locale): TermText {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as TermText;
}
