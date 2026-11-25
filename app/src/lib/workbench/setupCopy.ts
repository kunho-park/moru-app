import type { Locale } from './ipc';

const words = {
  login: ['로그인', 'Sign-in', 'ログイン', '登录'],
  optional: ['선택 사항', 'Optional', '任意', '可选'],
  continueWithout: ['로그인 없이 계속', 'Continue without signing in', 'ログインせずに続ける', '不登录，继续'],
  continueWith: ['{name} 연결로 계속', 'Continue with {name}', '{name} で続ける', '使用 {name} 继续'],
  plans: ['구독으로 로그인', 'Subscription sign-in', 'サブスクリプションでログイン', '使用订阅登录'],
  search: ['제공자 검색', 'Find a provider', 'プロバイダーを検索', '搜索提供商'],
  checking: ['확인 중', 'Checking', '確認中', '正在检查'],
  unknown: ['확인할 수 없음', 'Could not verify', '確認できません', '无法确认'],
  unreachable: ['응답 없음', 'No response', '応答なし', '无响应'],
  available: ['실행 중', 'Running', '実行中', '运行中'],
  responded: ['모델 목록 응답', 'Catalog responded', '一覧の応答あり', '目录已响应'],
  found: ['모델 {n}개', '{n} models', 'モデル {n} 件', '{n} 个模型'],
  signedIn: ['로그인됨', 'Signed in', 'ログイン済み', '已登录'],
  needsLogin: ['로그인 필요', 'Sign-in required', 'ログインが必要', '需要登录'],
  findAgain: ['다시 찾기', 'Find again', '再検索', '重新查找'],
  claudeSite: ['공식 사이트 전용', 'Website only', '公式サイト専用', '仅限官网'],
  community: ['moru.gg 계정', 'moru.gg account', 'moru.gg アカウント', 'moru.gg 账户'],
  savedModel: ['저장된 모델', 'Saved model', '保存済みモデル', '已保存的模型'],
  apiCatalog: ['공개 API 모델 목록', 'Public API catalog', '公開 API のモデル一覧', '公开 API 模型目录'],
  keyUnverified: ['키 저장 여부 미확인', 'Saved key not checked', 'キーの保存状況は未確認', '未检查密钥保存状态'],
  saveUnconfirmed: ['저장 결과를 확인할 수 없어요. 다시 시도하기 전에 보안 저장소 창을 확인해 주세요.', 'Save not confirmed. Check the key storage prompt before retrying.', '保存結果を確認できません。再試行前にキーチェーンの画面を確認してください。', '无法确认保存结果。重试前请检查密钥存储提示窗口。'],
  savePending: ['보안 저장소 응답 대기', 'Waiting for key storage', 'キーチェーンの応答待ち', '等待密钥存储响应'],
  where: ['어디서', 'Provider', '提供元', '提供商'],
  context: ['컨텍스트', 'Context', 'コンテキスト', '上下文'],
  price: ['100만 토큰당 · 입력 / 출력', 'Per 1M tokens · In / out', '100万トークンあたり・入力 / 出力', '每百万词元 · 输入 / 输出'],
  speed: ['속도', 'Speed', '速度', '速度'],
  tools: ['도구 호출', 'Tool calls', 'ツール呼び出し', '工具调用'],
  toolsOnly: ['도구 호출 되는 것만', 'Tool-capable only', 'ツール対応のみ', '仅支持工具调用'],
  yes: ['돼요', 'Yes', '対応', '支持'],
  no: ['안 돼요', 'No', '非対応', '不支持'],
  unavailable: ['정보 없음', 'Not available', '情報なし', '暂无信息'],
  useModels: ['선택한 모델로 계속', 'Continue with selected models', '選択したモデルで続ける', '使用所选模型继续'],
  own: ['내 모드팩', 'My modpack', '自分の Modpack', '我的整合包'],
  selectPack: ['모드팩 선택', 'Choose a modpack', 'Modpack を選択', '选择整合包'],
  bundled: ['앱에 포함된 예제', 'Bundled example', '同梱のサンプル', '应用内置示例'],
  openSelected: ['선택한 모드팩 확인', 'Check selected modpack', '選択した Modpack を確認', '检查所选整合包'],
  skipTutorial: ['튜토리얼 건너뛰기', 'Skip tutorial', 'チュートリアルをスキップ', '跳过教程'],
  addKey: ['API 키 더 붙이기', 'Add an API key', 'API キーを追加', '添加 API 密钥'],
  more: ['제공자 더 보기', 'More providers', 'さらに表示', '更多提供商'],
  fewer: ['접기', 'Show fewer', '閉じる', '收起'],
  moreModels: ['모델 더 보기', 'Show more models', 'モデルをもっと表示', '显示更多模型'],
} as const;

type SetupCopy = Record<keyof typeof words, string>;
function column(index: 0 | 1 | 2 | 3): SetupCopy {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index]])) as SetupCopy;
}
export const setupCopy = {
  ko: column(0), en: column(1), ja: column(2), 'zh-CN': column(3),
} satisfies Record<Locale, SetupCopy>;
