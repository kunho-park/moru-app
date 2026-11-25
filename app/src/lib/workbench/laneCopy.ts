import type { Locale } from './ipc';

const labels = {
  ko: { working: '일하는 중', queued: '기다림', left: '남은 파일', done: '끝남', lastRate: '직전 응답', perMinute: '문구/분', collapse: '작업 패널 접기', expand: '작업 패널 펼치기', stop: '중지', reported: '확인한 파일', replies: '요청과 응답 보기' },
  en: { working: 'Working', queued: 'Queued', left: 'Remaining files', done: 'Done', lastRate: 'Last reply', perMinute: 'strings/min', collapse: 'Collapse job panel', expand: 'Expand job panel', stop: 'Stop', reported: 'Reported files', replies: 'View request and reply' },
  ja: { working: '作業中', queued: '待機中', left: '残りのファイル', done: '完了', lastRate: '前回の応答', perMinute: '文/分', collapse: '作業パネルを閉じる', expand: '作業パネルを開く', stop: '中止', reported: '確認済みファイル', replies: 'リクエストと応答を表示' },
  'zh-CN': { working: '工作中', queued: '等待中', left: '剩余文件', done: '已完成', lastRate: '上次回复', perMinute: '条/分钟', collapse: '收起任务面板', expand: '展开任务面板', stop: '停止', reported: '已报告文件', replies: '查看请求和回复' },
};

export function laneCopy(locale: Locale) { return labels[locale]; }
