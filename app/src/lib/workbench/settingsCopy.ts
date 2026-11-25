import type { Locale } from './ipc';

export const settingsCopy = {
  ko: {
    participation: '모루 참여', share: '검증된 번역팩 자동 공개', errors: '번역 실패 건수 보고', unsupported: '미지원 파일 수 보고',
    scope: '공개·보고 범위', scopeDetail: '공개: 번역팩과 모드팩 정보. 보고: 로그인한 계정에서 건수, 설치 식별자, 앱 버전, 번역 언어를 전송해요. 원본 파일과 로그는 보내지 않아요.',
    saveError: '설정을 저장하지 못했어요.', roles: '모델 역할', model: '모델', accounts: '모델 계정과 연결',
    unsaved: '저장 전', general: '일반', manage: '계정 관리', manual: '모델 ID 직접 입력',
    storedOnly: '설정만 저장',
    efforts: '모델별 추론 강도', effort: '추론 강도', automatic: '모델 기본값', fixed: '강도 조절 미지원', unknown: '지원 단계 정보 없음', unavailable: '지금은 선택할 수 없어요',
    minimal: '최소', low: '낮음', medium: '보통', high: '높음', xhigh: '매우 높음', max: '최대',
    compact: '짧은 줄 묶어 번역', compactDetail: '새 작업에서 조건에 맞는 짧은 줄만 한 번에 최대 30줄 대신 60줄까지 번역해요. 검증 기준은 같아요.',
  },
  en: {
    participation: 'Contribute to moru', share: 'Auto-publish validated translation packs', errors: 'Report failed translation counts', unsupported: 'Report unsupported file counts',
    scope: 'What gets shared', scopeDetail: 'Published: the translation pack and modpack details. Reports sent while signed in include counts, installation ID, app version and translation languages. Original files and logs are not sent.',
    saveError: 'Could not save settings.', roles: 'Model roles', model: 'Model', accounts: 'Model accounts and connections',
    unsaved: 'Not saved', general: 'General', manage: 'Manage account', manual: 'Enter model ID',
    storedOnly: 'Assignment only',
    efforts: 'Reasoning effort by model', effort: 'Reasoning effort', automatic: 'Model default', fixed: 'Not adjustable', unknown: 'Supported levels unknown', unavailable: 'Currently unavailable',
    minimal: 'Minimal', low: 'Low', medium: 'Medium', high: 'High', xhigh: 'Extra high', max: 'Maximum',
    compact: 'Batch short lines', compactDetail: 'New jobs translate up to 60 eligible short lines per request instead of 30. Validation stays the same.',
  },
  ja: {
    participation: 'moru への参加', share: '検証済み翻訳パックを自動公開', errors: '翻訳の失敗件数を報告', unsupported: '未対応のファイル数を報告',
    scope: '公開・報告の範囲', scopeDetail: '公開対象は翻訳パックと Modpack 情報です。ログイン中の報告には件数、インストール ID、アプリのバージョン、翻訳言語が含まれます。元ファイルとログは送信しません。',
    saveError: '設定を保存できませんでした。', roles: 'モデルの役割', model: 'モデル', accounts: 'モデルのアカウントと接続',
    unsaved: '未保存', general: '一般', manage: 'アカウント管理', manual: 'モデル ID を入力',
    storedOnly: '設定のみ保存',
    efforts: 'モデル別の推論強度', effort: '推論強度', automatic: 'モデルの既定値', fixed: '強度調整に非対応', unknown: '対応する強度は不明', unavailable: '現在は選択できません',
    minimal: '最小', low: '低', medium: '中', high: '高', xhigh: '非常に高い', max: '最大',
    compact: '短い行をまとめて翻訳', compactDetail: '新しいジョブでは、条件を満たす短い行に限り、1回あたり最大30行から60行に増やします。検証基準は変わりません。',
  },
  'zh-CN': {
    participation: '参与 moru', share: '自动发布已验证的翻译包', errors: '报告翻译失败项数', unsupported: '报告不支持的文件数',
    scope: '发布与报告范围', scopeDetail: '发布内容为翻译包和整合包信息。登录后发送的报告包括数量、安装标识符、应用版本和翻译语言。不发送原始文件或日志。',
    saveError: '未能保存设置。', roles: '模型角色', model: '模型', accounts: '模型账户和连接',
    unsaved: '未保存', general: '常规', manage: '管理账户', manual: '输入模型 ID',
    storedOnly: '仅保存设置',
    efforts: '各模型的推理强度', effort: '推理强度', automatic: '模型默认值', fixed: '不支持调整强度', unknown: '支持的强度未知', unavailable: '当前不可选',
    minimal: '最低', low: '低', medium: '中', high: '高', xhigh: '很高', max: '最高',
    compact: '合并翻译短行', compactDetail: '仅对新任务生效。符合条件的短行每次最多翻译60行，而不是30行。验证标准不变。',
  },
} satisfies Record<Locale, Record<string, string>>;
