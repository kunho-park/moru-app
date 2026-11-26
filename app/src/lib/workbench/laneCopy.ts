import type { Locale } from './ipc';

const labels = {
  ko: { working: '일하는 중', queued: '기다림', left: '남은 파일', done: '끝남', perMinute: '분당 {n}줄', remaining: '남은 ≈ {time}', leftRows: '남은 {n}줄', concurrent: '동시 {n} /', ceiling: '동시 요청 한도', fewer: '동시 요청 줄이기', more: '동시 요청 늘리기', ceilingError: '동시 요청 수를 바꾸지 못했어요.', in: '{time} 뒤', now: '지금', cost: '비용', collapse: '작업 패널 접기', expand: '작업 패널 펼치기', stop: '중지', reported: '확인한 파일', replies: '요청과 응답 보기', remoteBatches: '제출 {n}묶음 · 대기 {time}' },
  en: { working: 'Working', queued: 'Queued', left: 'Remaining files', done: 'Done', perMinute: '{n} lines/min', remaining: '≈ {time} left', leftRows: '{n} lines left', concurrent: 'At once {n} /', ceiling: 'Most requests at once', fewer: 'Fewer at once', more: 'More at once', ceilingError: 'Could not change requests at once.', in: 'in {time}', now: 'now', cost: 'Cost', collapse: 'Collapse job panel', expand: 'Expand job panel', stop: 'Stop', reported: 'Reported files', replies: 'View request and reply', remoteBatches: '{n} batches out · waiting {time}' },
  ja: { working: '作業中', queued: '待機中', left: '残りのファイル', done: '完了', perMinute: '毎分 {n} 行', remaining: '残り ≈ {time}', leftRows: '残り {n} 行', concurrent: '同時 {n} /', ceiling: '同時リクエストの上限', fewer: '同時リクエストを減らす', more: '同時リクエストを増やす', ceilingError: '同時リクエスト数を変更できませんでした。', in: '{time}後', now: '今', cost: '費用', collapse: '作業パネルを閉じる', expand: '作業パネルを開く', stop: '中止', reported: '確認済みファイル', replies: 'リクエストと応答を表示', remoteBatches: '送信 {n} 件 · 待機 {time}' },
  'zh-CN': { working: '工作中', queued: '等待中', left: '剩余文件', done: '已完成', perMinute: '每分钟 {n} 行', remaining: '剩余 ≈ {time}', leftRows: '剩余 {n} 行', concurrent: '并发 {n} /', ceiling: '并发请求上限', fewer: '减少并发请求', more: '增加并发请求', ceilingError: '无法更改并发请求数。', in: '{time}后', now: '现在', cost: '费用', collapse: '收起任务面板', expand: '展开任务面板', stop: '停止', reported: '已报告文件', replies: '查看请求和回复', remoteBatches: '已提交 {n} 批 · 等待 {time}' },
};

export function laneCopy(locale: Locale) { return labels[locale]; }
