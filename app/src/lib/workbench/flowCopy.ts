import type { Locale, SignInCause, TextKind, JobNeed } from './ipc';
import type { FixCategory, JobCard, JobStatus, PackRow, StageId } from './flow';
import { moreWords, problemKeys, problemWords } from './flowWords';

const col: Record<Locale, number> = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 };
type Entry = readonly [string, string, string, string];

const words = {
  ...problemWords,
  ...moreWords,
  // Topbar & navigation
  backToPacks: ['내 모드팩', 'My modpacks', 'マイ Modpack', '我的整合包'],
  chatOpen: ['말로 시키기', 'Ask moru', '言葉で頼む', '对话操作'],
  pastWork: ['지난 작업', 'Past work', '過去の作業', '历史任务'],
  settings: ['설정', 'Settings', '設定', '设置'],
  stepCheck: ['확인', 'Check', '確認', '检查'],
  stepStart: ['시작', 'Start', '開始', '开始'],
  stepWork: ['번역', 'Translate', '翻訳', '翻译'],
  stepDone: ['완료', 'Done', '完了', '完成'],
  navSteps: ['진행 단계', 'Progress steps', '進行ステップ', '进度步骤'],

  // Theme
  appearance: ['화면 테마', 'Appearance', '外観', '外观主题'],
  themeDark: ['어둡게', 'Dark', 'ダーク', '深色'],
  themeLight: ['밝게', 'Light', 'ライト', '浅色'],
  themeSystem: ['시스템', 'System', 'システム', '跟随系统'],

  // Step 0 — Connect AI (never uses "모델" on main path)
  connectTitle: ['어떤 AI로 번역할까요?', 'Which AI should translate?', 'どの AI で翻訳しますか？', '要使用哪个 AI 进行翻译？'],
  connectLooking: ['AI 찾는 중', 'Checking AIs', 'AI を検索中', '正在查找 AI'],
  connectNoneSub: ['로그인 · API 키 · 로컬 서버', 'Sign in · API key · Local server', 'ログイン · API キー · ローカル', '登录 · API 密钥 · 本地服务'],
  connectBrowserTitle: ['브라우저에서 로그인해 주세요', 'Sign in in your browser', 'ブラウザでログインしてください', '请在浏览器中登录'],
  connectBrowserSub: ['브라우저 응답 대기 중', 'Waiting for browser', 'ブラウザの応答待ち', '等待浏览器响应'],
  connectCodeTitle: ['브라우저에 코드를 입력해 주세요', 'Enter this code in your browser', 'ブラウザにコードを入力してください', '请在浏览器中输入代码'],
  connectCodeSub: ['로그인 페이지 · 아래 코드 입력', 'Sign-in page · enter code below', 'ログインページ · 下のコードを入力', '登录页 · 输入下方代码'],
  connectFailedTitle: ['로그인을 마치지 못했어요', 'Could not finish signing in', 'ログインを完了できませんでした', '未能完成登录'],
  connectPlanSmallTitle: ['이 요금제에서는 사용할 수 없어요', 'This plan is not eligible', 'このプランでは利用できません', '当前套餐无法使用'],
  connectCancelledTitle: ['로그인을 취소했어요', 'Sign-in cancelled', 'ログインをキャンセルしました', '已取消登录'],
  connectKeyTryingTitle: ['연결 확인 중', 'Checking connection', '接続を確認中', '正在验证连接'],
  connectPickFailedTitle: ['{name} 연결을 확인하지 못했어요', 'Could not connect to {name}', '{name} に接続できませんでした', '无法连接 {name}'],
  installClaude: ['설치 페이지 열기', 'Open the install page', 'インストールページを開く', '打开安装页面'],
  updateClaude: ['업데이트 방법 보기', 'How to update', '更新方法を見る', '查看更新方法'],
  connectKeyRefusedTitle: ['키를 확인하지 못했어요', 'Could not verify the key', 'キーを確認できませんでした', '无法验证密钥'],
  startWithAi: ['{name} 시작', 'Start with {name}', '{name} で始める', '使用 {name} 开始'],
  signInWith: ['{name} 로그인', 'Sign in with {name}', '{name} でログイン', '登录 {name}'],
  signInHere: ['로그인', 'Sign in', 'ログイン', '登录'],
  signInByCode: ['코드로 로그인', 'Sign in with code', 'コードでログイン', '使用代码登录'],
  openCodeBrowser: ['브라우저에서 코드 입력', 'Open code page', 'ブラウザでコードを入力', '在浏览器输入代码'],
  copyCode: ['코드 복사', 'Copy code', 'コードをコピー', '复制代码'],
  codeCopied: ['코드를 복사했어요', 'Code copied', 'コードをコピーしました', '已复制代码'],
  retrySignIn: ['다시 로그인하기', 'Try signing in again', 'もう一度ログイン', '重新登录'],
  connectWithApiKey: ['API 키로 연결', 'Connect with API key', 'API キーで接続', '使用 API 密钥连接'],
  connectOtherWay: ['다른 AI 연결', 'Connect another AI', '別の AI を接続', '连接其他 AI'],
  connectCustomServer: ['직접 서버 주소 입력', 'Use custom server', 'カスタムサーバーを使う', '使用自定义服务器'],
  connectAndStart: ['연결하고 시작', 'Connect and start', '接続して開始', '连接并开始'],
  chooseLater: ['나중에 정하기', 'Choose later', 'あとで決める', '稍后再说'],
  findAgain: ['다시 찾기', 'Check again', 'もう一度探す', '重新查找'],
  cancelSignIn: ['로그인 취소', 'Cancel sign-in', 'ログインをキャンセル', '取消登录'],
  aiPlanNote: ['구독 한도 · 추가 비용 없음', 'Plan limit · no extra cost', 'プラン枠 · 追加費用なし', '订阅额度 · 无额外费用'],
  aiOrgNote: ['{org} · 사용량별 과금', '{org} · pay per use', '{org} · 従量課金', '{org} · 按量计费'],
  aiKeyNote: ['사용량별 과금', 'Pay per use', '従量課金', '按量计费'],
  aiLocalNote: ['무료 · 로컬', 'Free · local', '無料 · ローカル', '免费 · 本机'],
  aiStateReady: ['바로 사용 가능', 'Ready now', 'すぐ使えます', '立即可用'],
  aiStateSignedOut: ['로그인 필요', 'Sign in needed', 'ログインが必要', '需要登录'],
  aiStateExpired: ['로그인 만료', 'Sign-in expired', 'ログイン期限切れ', '登录已过期'],
  aiStateNotInstalled: ['설치 안 됨', 'Not installed', '未インストール', '未安装'],
  aiStateTooOld: ['업데이트 필요', 'Needs update', 'アップデートが必要', '需要更新'],
  aiStateNeedsConsent: ['사용 권한 필요', 'Permission needed', '利用許可が必要', '需要授权'],
  aiStateOffline: ['실행 중 아님', 'Not running', '未起動', '未运行'],
  aiStateFailed: ['확인 실패', 'Check failed', '確認に失敗', '检查失败'],
  apiKeyPlaceholder: ['API 키를 붙여 넣으세요', 'Paste your API key', 'API キーを貼り付け', '粘贴 API 密钥'],
  serverUrlPlaceholder: ['https://example.com/v1', 'https://example.com/v1', 'https://example.com/v1', 'https://example.com/v1'],
  claudeCodeName: ['Claude Code', 'Claude Code', 'Claude Code', 'Claude Code'],
  codexName: ['ChatGPT (Codex)', 'ChatGPT (Codex)', 'ChatGPT (Codex)', 'ChatGPT (Codex)'],

  // Step 1 — Packs (Home)
  myModpacks: ['내 모드팩', 'My modpacks', 'マイ Modpack', '我的整合包'],
  pickTitle: ['어떤 모드팩을 번역할까요?', 'Which modpack to translate?', 'どの Modpack を翻訳しますか？', '要翻译哪个整合包？'],
  packCount: ['{n}개', '{n}', '{n} 件', '{n} 个'],
  mapOrZip: ['맵 · ZIP', 'Map · ZIP', 'マップ · ZIP', '地图 · ZIP'],
  otherFolder: ['다른 폴더', 'Other folder', '別のフォルダー', '其他文件夹'],
  loadingPacks: ['설치된 모드팩 찾는 중', 'Finding installed modpacks', 'Modpack を検索中', '正在查找整合包'],
  emptyPacksTitle: ['찾은 모드팩 없음', 'No modpacks found', 'Modpack が見つかりません', '未找到整合包'],
  emptyPacksSub: ['폴더 · ZIP · 맵 직접 선택', 'Pick a folder, ZIP, or map', 'フォルダー · ZIP · マップを選択', '直接选择文件夹 · ZIP · 地图'],
  checkedLaunchers: ['확인한 런처', 'Launchers checked', '確認したランチャー', '已检查的启动器'],
  launcherNotFound: ['폴더 없음', 'Not found', '未検出', '未找到'],
  launcherEmpty: ['0개', '0 packs', '0 件', '0 个'],
  dropAnywhere: ['폴더 · ZIP · 맵을 창 어디에나 끌어다 놓기', 'Drop a folder, ZIP, or map anywhere', 'フォルダー・ZIP・マップをここにドロップ', '将文件夹 · ZIP · 地图拖到窗口任意处'],
  choosePackFolder: ['모드팩 폴더 고르기', 'Choose folder', 'フォルダーを選ぶ', '选择文件夹'],
  searchPacks: ['모드팩 검색', 'Search modpacks', 'Modpack を検索', '搜索整合包'],
  allLaunchers: ['전체', 'All', 'すべて', '全部'],
  viewRunning: ['열기', 'Open', '開く', '查看'],
  viewFinished: ['결과 보기', 'View result', '結果を見る', '查看结果'],
  finishedInBg: ['완료', 'Finished', '完了', '已完成'],
  stateShared: ['moru.gg에 있음', 'On moru.gg', 'moru.gg にあり', 'moru.gg 已有'],
  stateUpdatedPlain: ['업데이트됨', 'Updated', '更新あり', '有更新'],
  stateTranslated: ['번역됨', 'Translated', '翻訳済み', '已翻译'],
  stateApplied: ['게임 적용됨', 'In game', 'ゲーム適用済み', '已应用'],
  stateNew: ['번역 전', 'Not translated', '未翻訳', '未翻译'],
  ctaTakeShared: ['바로 받기', 'Get now', 'すぐ入手', '立即获取'],
  ctaUpdatePack: ['새 줄만 번역', 'Translate new', '新しい行だけ', '只译新增'],
  ctaTranslate: ['번역하기', 'Translate', '翻訳する', '开始翻译'],
  ctaOpenPack: ['열기', 'Open', '開く', '打开'],
  unreadableLauncher: ['{launcher} 폴더를 읽지 못했어요', 'Could not read {launcher}', '{launcher} を読み込めませんでした', '无法读取 {launcher}'],
  pickFolderAgain: ['폴더 지정', 'Choose folder', 'フォルダーを指定', '指定文件夹'],
  resetFolder: ['기본값', 'Reset', '既定', '默认'],
  openingPack: ['여는 중…', 'Opening…', '開いています…', '正在打开…'],
  v20BannerTitle: ['moru 2.1 업데이트됨', 'Updated to moru 2.1', 'moru 2.1 に更新', '已更新至 moru 2.1'],
  v20BannerSub: ['2.0 작업 · 지난 작업에서 열기 · 한 번에 전체 검수', '2.0 jobs in Past work · one-click full review', '2.0 の作業は過去の作業から · まとめて校正可', '2.0 任务保留在历史任务 · 支持一键全文审校'],
  dismiss: ['닫기', 'Dismiss', '閉じる', '关闭'],
  pageInfo: ['{from}–{to} / {total}', '{from}–{to} of {total}', '{from}–{to} / {total}', '{from}–{to} / {total}'],
  mapPickerTitle: ['맵이나 ZIP 고르기', 'Choose a map or a ZIP', 'マップか ZIP を選ぶ', '选择地图或 ZIP'],
  mapFolderDesc: ['saves 월드 폴더', 'Extracted saves folder', 'saves ワールドフォルダー', 'saves 世界文件夹'],
  mapZipDesc: ['맵이나 모드팩 파일', 'A map or a modpack', 'マップか Modpack', '地图或整合包'],

  // Step 2 — Check
  checkingTitle: ['모드팩을 살펴보고 있어요', 'Checking the modpack', 'Modpack を確認しています', '正在检查整合包'],
  checkingFiles: ['파일 {done} / {total}', '{done} / {total} {total|file|files}', '{done} / {total} ファイル', '{done} / {total} 个文件'],
  checkingCounted: ['파일 {done}개 확인', '{done} {done|file|files} checked', '{done} ファイル確認', '已检查 {done} 个文件'],
  sharedTitle: ['moru.gg에 이미 번역이 있어요', 'Already on moru.gg', 'moru.gg に翻訳があります', 'moru.gg 上已有翻译'],
  sharedExact: ['{version} 일치 · 파일 {files}개 · {downloads}회', 'Exact {version} · {files} {files|file|files} · {downloads} {downloads|download|downloads}', '{version} 一致 · {files} ファイル · {downloads} 回', '{version} 一致 · {files} 个文件 · {downloads} 次'],
  sharedOlder: ['이전 {version} · 파일 {files}개', 'Earlier {version} · {files} {files|file|files}', '旧 {version} · {files} ファイル', '旧版 {version} · {files} 个文件'],
  sharedCostFree: ['무료 · 바로 적용', 'Free · Instant apply', '無料 · すぐ適用', '免费 · 立即应用'],
  sharedInstead: ['직접 번역 시 {lines}줄', 'Translate anew: {lines} {lines|line|lines}', '新規翻訳時 {lines} 行', '自行翻译需 {lines} 行'],
  takeSharedCta: ['바로 받아서 게임에 넣기', 'Get and apply', 'すぐ入手して適用', '立即获取并应用'],
  takingDownload: ['번역팩 받는 중', 'Downloading pack', '翻訳パックを取得中', '正在下载翻译包'],
  takingApplying: ['게임에 넣는 중', 'Applying to game', 'ゲームに適用中', '正在应用到游戏'],
  translateAnywayCta: ['직접 새로 번역하기', 'Translate anew', '自分で新しく翻訳', '改为重新翻译'],
  nothingTranslatedTitle: ['이미 다 번역된 모드팩이에요', 'Already translated', '翻訳済みの Modpack です', '此整合包已全部翻译'],
  nothingExistingTitle: ['이미 선택한 언어가 들어 있어요', 'Language already included', 'すでにその言語があります', '已包含目标语言'],
  nothingEmptyTitle: ['번역할 글이 없어요', 'No translatable text', '翻訳できる文がありません', '没有可翻译的文本'],
  nothingFacts: ['파일 {files}개 · {lines}줄', '{files} {files|file|files} · {lines} {lines|line|lines}', '{files} ファイル · {lines} 行', '{files} 个文件 · {lines} 行'],
  putInGameNow: ['게임에 넣기', 'Apply to game', 'ゲームに入れる', '应用到游戏'],
  openDoneJob: ['완료된 작업 보기', 'Open completed job', '完了した作業を開く', '查看已完成任务'],
  pickOtherPack: ['다른 모드팩 고르기', 'Choose another pack', '別の Modpack を選ぶ', '选择其他整合包'],
  checkFailedTitle: ['모드팩을 읽지 못했어요', 'Could not read the modpack', 'Modpack を読み込めませんでした', '无法读取整合包'],
  checkAgain: ['다시 확인하기', 'Check again', 'もう一度確認', '重新检查'],

  // Step 3 — Start
  startTitleFresh: ['{lines}줄을 번역할까요?', 'Translate {lines} {lines|line|lines}?', '{lines} 行を翻訳しますか？', '要翻译 {lines} 行吗？'],
  startTitleUpdated: ['새 {lines}줄만 번역할까요?', 'Translate {lines} new {lines|line|lines}?', '新しい {lines} 行だけ翻訳しますか？', '只翻译新增的 {lines} 行吗？'],
  startTitleMap: ['맵에서 {lines}줄을 찾았어요', 'Found {lines} {lines|line|lines} in this map', 'マップから {lines} 行見つかりました', '在地图中找到 {lines} 行'],
  startTitleMapPictures: ['맵에서 그림 {pictures}장을 찾았어요', 'Found {pictures} {pictures|picture|pictures} in this map', 'マップから画像 {pictures} 枚見つかりました', '在地图中找到 {pictures} 张图片'],
  startTitlePackPictures: ['메뉴 · 안내서 그림 최대 {pictures}장을 확인할까요?', 'Check up to {pictures} menu & guide {pictures|picture|pictures}?', 'メニュー・ガイド画像を最大 {pictures} 枚確認しますか？', '要检查最多 {pictures} 张菜单与指南图片吗？'],
  startTitleNothing: ['번역할 줄이 남아 있지 않아요', 'No lines left to translate', '翻訳する行が残っていません', '没有剩余可翻译的行'],
  startTitleNoAi: ['번역할 AI를 먼저 연결해 주세요', 'Connect an AI first', '先に AI を接続してください', '请先连接一个 AI'],
  startCtaFresh: ['번역 시작', 'Start translation', '翻訳を始める', '开始翻译'],
  startCtaUpdated: ['새 {lines}줄 번역', 'Translate {lines} new {lines|line|lines}', '新しい {lines} 行を翻訳', '翻译新增 {lines} 行'],
  startCtaMap: ['맵 번역 시작', 'Start map translation', 'マップの翻訳を始める', '开始翻译地图'],
  startCtaConnectAi: ['AI 연결하기', 'Connect an AI', 'AI を接続する', '连接 AI'],
  startCtaRestoreAll: ['모두 다시 포함하기', 'Include all again', 'すべて戻す', '全部重新包含'],
  startCounting: ['계산 중…', 'Counting…', '計算中…', '统计中…'],
  startStarting: ['시작 중…', 'Starting…', '開始中…', '启动中…'],
  factKept: ['이전 번역 유지 {n}줄', 'Kept from before · {n}', '前の翻訳を維持 {n} 行', '保留旧译文 {n} 行'],
  factRemembered: ['전에 번역한 {n}줄은 무료', '{n} {n|line|lines} translated before · free', '前に翻訳した {n} 行は無料', '之前译过的 {n} 行免费'],
  factExisting: ['이미 번역됨 {n}줄', 'Already translated · {n}', '翻訳済み {n} 行', '已有译文 {n} 行'],
  factLeftOutMods: ['라이브러리 {mods}개 제외 ({lines}줄)', '{mods} library {mods|mod|mods} skipped ({lines})', 'ライブラリ {mods} 件除外 ({lines} 行)', '排除 {mods} 个前置模组 ({lines} 行)'],
  factLeftOutLines: ['제외 {lines}줄', 'Left out · {lines}', '除外 {lines} 行', '已排除 {lines} 行'],
  factUnreadable: ['읽지 못한 파일 {n}개', '{n} unreadable {n|file|files}', '読めないファイル {n} 件', '{n} 个无法读取的文件'],
  factMapChunks: ['읽지 못한 청크 {n}개', '{n} unreadable {n|chunk|chunks}', '読めないチャンク {n} 件', '{n} 个无法读取的区块'],
  factMapProtected: ['명령어 보호 {n}개 원문 유지', '{n} command {n|string|strings} kept', 'コマンド保護 {n} 件', '保留 {n} 条命令原文'],
  factBehind: ['대기 · {pack} 다음 순서', 'Queued after {pack}', '待機 · {pack} の次', '排队 · 在 {pack} 之后'],
  capLinePaid: ['최대 US{cap} · {payer} 사용량별 과금', 'Up to US{cap} · {payer} pay per use', '最大 US{cap} · {payer} 従量課金', '上限 US{cap} · {payer} 按量计费'],
  capLineOrg: ['최대 US{cap} · {org} 조직 과금', 'Up to US{cap} · billed to {org}', '最大 US{cap} · {org} 組織課金', '上限 US{cap} · {org} 组织计费'],
  capLineUnpriced: ['단가 미확인 · 상한 없음 ({model})', 'Price unknown · no cap ({model})', '単価不明 · 上限なし ({model})', '单价未知 · 无上限 ({model})'],
  capLinePlan: ['구독 한도 · 추가 비용 없음', 'Plan limit · no extra cost', 'プラン枠 · 追加費用なし', '订阅额度 · 无额外费用'],
  capLineFree: ['무료 · 로컬', 'Free · local', '無料 · ローカル', '免费 · 本机'],
  presetQuick: ['빠르게', 'Quick', 'すばやく', '快速'],
  presetQuickDesc: ['빠른 번역 · 문제 줄 검수', 'Fast translate · Flagged review', '高速翻訳 · 問題行のみ確認', '快速翻译 · 仅审问题行'],
  presetBalanced: ['균형', 'Balanced', 'バランス', '均衡'],
  presetBalancedDesc: ['용어 통일 · 번역 · 전체 검수', 'Terms · Translate · Full review', '用語統一 · 翻訳 · 全行確認', '统一术语 · 翻译 · 全文审校'],
  presetBest: ['최고 품질', 'Best quality', '最高品質', '最佳质量'],
  presetBestDesc: ['최고 AI · 용어 · 번역 · 전체 검수', 'Best AI · Terms · Full review', '最上位 AI · 用語 · 翻訳 · 全行確認', '最强 AI · 术语 · 翻译 · 全文审校'],
  recommendedTag: ['추천', 'Recommended', 'おすすめ', '推荐'],
  pricePlanShare: ['추가 비용 없음', 'No extra cost', '追加費用なし', '无额外费用'],
  planShareDetail: ['한도 약 {low}~{high}%', '~{low}–{high}% of limit', '枠の約 {low}～{high}%', '约占额度 {low}-{high}%'],
  priceFree: ['무료', 'Free', '無料', '免费'],
  priceUnknown: ['단가 미확인', 'Price unknown', '単価不明', '单价未知'],
  timeUnknown: ['시간 미확인', 'Time varies', '時間は変動', '耗时不定'],
  slowToggle: ['느긋하게 · 약 반값', 'Slow mode · half price', 'ゆっくり · 約半額', '慢速模式 · 约半价'],
  slowMeta: ['{price} · {time}', '{price} · {time}', '{price} · {time}', '{price} · {time}'],
  switchApply: ['끝나면 게임에 넣기', 'Apply to game', '終わったらゲームに入れる', '完成后应用到游戏'],
  switchApplyMapLabel: ['번역된 맵 사본 저장', 'Save translated map copy', '翻訳済みマップを保存', '保存译文地图副本'],
  switchApplyMeta: ['리소스팩 · 언어 설정', 'Resource pack · Language', 'リソースパック · 言語設定', '资源包 · 语言设置'],
  switchApplyMapMeta: ['원본 유지 · 사본 저장', 'Original kept · New copy', '原本維持 · コピー保存', '保留原图 · 另存副本'],
  switchShare: ['moru.gg에 나누기', 'Share on moru.gg', 'moru.gg で共有', '分享到 moru.gg'],
  switchShareMeta: ['공개 · 원클릭 받기', 'Public · One-click download', '公開 · ワンクリック入手', '公开 · 一键获取'],
  switchPicturesLabel: ['벽의 그림 번역', 'Translate wall pictures', '壁の画像を翻訳', '翻译墙上图片'],
  switchPicturesMeta: ['그림 {n}장', '{n} {n|picture|pictures}', '画像 {n} 枚', '{n} 张图片'],
  switchPicturesOffMeta: ['그림 {n}장 · 제외', '{n} {n|picture|pictures} · Left out', '画像 {n} 枚 · 除外', '{n} 张图片 · 已排除'],
  switchPicturesBlindMeta: ['지금 AI는 그림을 못 봐요 · 그림 {n}장 원문 유지', 'This AI can’t see pictures · {n} {n|picture stays|pictures stay} original', '今の AI は画像を見られません · 画像 {n} 枚は原文のまま', '当前 AI 无法查看图片 · {n} 张图片保留原文'],
  switchPackPicturesLabel: ['메뉴 · 안내서 그림 번역', 'Translate menu & guide pictures', 'メニュー・ガイド画像を翻訳', '翻译菜单与指南图片'],
  switchPackPicturesMeta: ['최대 {n}장 확인', 'Check up to {n}', '最大 {n} 枚を確認', '最多检查 {n} 张'],
  switchPackPicturesOffMeta: ['최대 {n}장 · 제외', 'Up to {n} · Left out', '最大 {n} 枚 · 除外', '最多 {n} 张 · 已排除'],
  switchPackPicturesBlindMeta: ['지금 AI는 그림을 못 봐요 · 최대 {n}장 원문 유지', 'This AI can’t see pictures · Up to {n} stay original', '今の AI は画像を見られません · 最大 {n} 枚は原文のまま', '当前 AI 无法查看图片 · 最多 {n} 张保留原文'],
  picturesReaderLine: ['{reader} 읽어요', 'Read by {reader}', '{reader} が読み取り', '由 {reader} 读取'],
  picturesReaderSuggest: ['{reader} 읽어요 · {better} 권장', 'Read by {reader} · {better} recommended', '{reader} が読み取り · {better} 推奨', '由 {reader} 读取 · 推荐 {better}'],
  picturesBlindSuggest: ['{better} 권장', '{better} recommended', '{better} 推奨', '推荐 {better}'],
  picturesReaderSwitch: ['바꾸기', 'Switch', '変更', '切换'],
  detailsBtn: ['자세히', 'Details', 'くわしく', '详细设置'],
  detailSheetTitle: ['번역 자세히 설정', 'Translation details', '翻訳のくわしい設定', '详细翻译设置'],
  detailCostSection: ['예상 비용 · 상한', 'Estimated cost & cap', '予想費用・上限', '预估费用与上限'],
  detailCostBoth: ['{about} · US{usd}', '{about} · US{usd}', '{about} · US{usd}', '{about} · US{usd}'],
  detailCapExact: ['최대 상한 US{cap}', 'Cap US{cap}', '上限 US{cap}', '上限 US{cap}'],
  detailLangSection: ['언어 · 말투', 'Language & tone', '言語・文体', '语言与风格'],
  detailScopeSection: ['번역할 범위', 'What to translate', '翻訳する範囲', '翻译范围'],
  detailAiSection: ['담당 AI 구성', 'Assigned AIs', '担当 AI の構成', 'AI 分配方案'],
  detailLoadingOffers: ['비용 · 시간 계산 중', 'Estimating cost & time', '費用・時間を計算中', '正在估算费用与耗时'],
  detailFooterLines: ['번역 대상 {lines}줄', '{lines} {lines|line|lines} to translate', '翻訳対象 {lines} 行', '待译 {lines} 行'],

  // Step 4 — Working
  workStartingTitle: ['준비하고 있어요', 'Getting ready', '準備しています', '正在准备'],
  workPicturesTitle: ['그림 속 글자를 읽고 있어요', 'Reading words in pictures', '画像の中の文字を読んでいます', '正在读取图片中的文字'],
  workBriefTitle: ['모드팩을 파악하고 있어요', 'Reading the modpack', 'Modpack を把握しています', '正在分析整合包'],
  workTermsTitle: ['용어를 정리하고 있어요', 'Settling names & terms', '用語を整理しています', '正在统一术语'],
  workWorkingTitle: ['번역하고 있어요', 'Translating', '翻訳しています', '正在翻译'],
  workReviewingTitle: ['번역을 검수하고 있어요', 'Reviewing', '確認・校正しています', '正在审校'],
  workRedoTitle: ['번역을 다듬고 있어요', 'Polishing the lines', '訳文を整えています', '正在润色译文'],
  workPlaceTitle: ['게임에 넣고 있어요', 'Applying to game', 'ゲームに入れています', '正在应用到游戏'],
  workShareTitle: ['moru.gg에 나누고 있어요', 'Sharing on moru.gg', 'moru.gg で共有しています', '正在分享到 moru.gg'],
  workFinishingTitle: ['마무리하고 있어요', 'Finishing up', '仕上げています', '正在收尾'],
  workQueuedTitle: ['순서를 기다리고 있어요', 'Waiting in line', '順番待ち', '正在排队'],
  workPausedTitle: ['잠시 멈춰 두었어요', 'Paused', '一時停止中', '已暂停'],
  workStoppedTitle: ['그만둔 번역이에요', 'Stopped', '中止した翻訳', '已停止'],
  workPausedLimitTitle: ['한도에 닿아 멈춰 있어요', 'Paused at usage limit', '利用上限で一時停止', '达到限额已暂停'],
  workWaitLimitTitle: ['한도가 풀리길 기다리고 있어요', 'Waiting for limit', '上限解除待ち', '等待限额恢复'],
  workWaitNetworkTitle: ['인터넷 연결을 기다리고 있어요', 'Waiting for network', 'ネットワーク待ち', '等待网络连接'],
  workWaitRetryTitle: ['잠시 뒤 다시 시도해요', 'Retrying shortly', 'まもなく再試行', '稍后自动重试'],
  reassureBackground: ['창 닫아도 계속 진행', 'Runs with window closed', 'ウィンドウを閉じても継続', '关闭窗口也会继续'],
  reassureKeepOpen: ['창 유지 필요 · 최소화 가능', 'Keep window open · Minimize OK', 'ウィンドウ維持 · 最小化可', '需保持窗口 · 可最小化'],
  timeLeft: ['{time} 남음', '{time} left', '残り {time}', '剩余 {time}'],
  linesCount: ['{done} / {total}줄', '{done} / {total} {total|line|lines}', '{done} / {total} 行', '{done} / {total} 行'],
  stageUnitLines: ['{n}줄', '{n} {n|line|lines}', '{n} 行', '{n} 行'],
  stageUnitPictures: ['{n}장', '{n} {n|picture|pictures}', '{n} 枚', '{n} 张'],
  stageUnitTerms: ['{n}개', '{n}', '{n} 件', '{n} 个'],
  stageUnitScenes: ['{n}건', '{n}', '{n} 件', '{n} 处'],
  speedPerMin: ['분당 {n}줄', '{n} {n|line|lines}/min', '{n} 行/分', '每分钟 {n} 行'],
  slowedBanner: ['속도 제한 · 동시 {n}개', 'Rate limited · {n} at once', '速度制限 · 同時 {n}', '限速 · 同时 {n} 路'],
  waitUntilExact: ['{time} 뒤 자동 재개', 'Resumes in {time}', '{time} 後に自動再開', '{time} 后自动继续'],
  waitUntilUnsure: ['약 {time} 뒤 재확인', 'Rechecking in ~{time}', '約 {time} 後に再確認', '约 {time} 后重新检查'],
  waitGoesOnToggle: ['한도 해제 시 자동 재개', 'Resume automatically when ready', '解除後に自動再開', '恢复后自动继续'],
  ctaContinueOtherAi: ['{name} 바로 이어서', 'Continue with {name}', '{name} で今すぐ続ける', '改用 {name} 继续'],
  ctaContinueWithThis: ['이 AI로 이어서', 'Continue with it', 'この AI で続ける', '用它继续'],
  ctaCheckNow: ['지금 다시 확인', 'Check now', '今すぐ確認', '立即检查'],
  ctaResume: ['이어서 번역', 'Resume', '再開', '继续翻译'],
  ctaPause: ['일시정지', 'Pause', '一時停止', '暂停'],
  ctaPausing: ['멈추는 중…', 'Pausing…', '停止中…', '暂停中…'],
  ctaCancelling: ['그만두는 중…', 'Stopping…', '中止中…', '停止中…'],
  ctaStop: ['그만두기', 'Stop', 'やめる', '停止'],
  ctaInspect: ['자세히', 'Inspect', 'くわしく', '详情'],
  crewPictures: ['그림 읽기 {n}', 'Pictures {n}', '画像 {n}', '图片 {n}'],
  crewActive: ['번역 {n}', 'Translating {n}', '翻訳 {n}', '翻译 {n}'],
  crewReview: ['검수 {n}', 'Reviewing {n}', '確認 {n}', '审校 {n}'],
  crewTerms: ['용어 {n}', 'Terms {n}', '用語 {n}', '术语 {n}'],
  crewRedo: ['재번역 {n}', 'Redoing {n}', '再翻訳 {n}', '重译 {n}'],
  tabLiveLines: ['실시간', 'Live', 'リアルタイム', '实时'],
  tabLiveTerms: ['용어', 'Terms', '用語', '术语'],
  tabLiveFixes: ['고친 표현', 'Fixes', '修正', '已修正'],
  briefAboutLabel: ['모드팩 소개', 'About this pack', 'Modpack について', '整合包简介'],
  briefVoicesLabel: ['말투 · 화자', 'Voices', '口調・話者', '语气与角色'],
  readingLabel: ['살펴보는 중인 원문', 'Reading from pack', '確認中の原文', '正在读取原文'],
  picturesReadingLabel: ['그림 {done} / {total}장 확인', '{done} / {total} {total|picture|pictures}', '画像 {done} / {total} 枚', '图片 {done} / {total} 张'],
  picturesUnreadCount: ['못 읽음 {n}장', '{n} unread', '未読 {n} 枚', '未读 {n} 张'],
  translatingBatchLabel: ['번역 중인 원문', 'Translating now', '翻訳中の原文', '正在翻译'],
  termsDecidingLabel: ['용어 결정 중 · {done} / {total}', 'Settling terms · {done} / {total}', '用語を決定中 · {done} / {total}', '正在统一术语 · {done} / {total}'],
  liveEmpty: ['작업 준비 중', 'Preparing', '準備中', '准备中'],
  liveFixesEmpty: ['고친 표현 없음', 'No fixes yet', '修正はまだありません', '暂无修正'],
  otherAisTitle: ['다른 AI로 이어서', 'Continue with another AI', '別の AI で続ける', '改用其他 AI 继续'],
  spentSoFar: ['{about} (US{usd})', 'US{usd}', '{about} (US{usd})', '{about} (US{usd})'],
  switchedNotice: ['자동 전환 · {model}', 'Switched · {model}', '自動切替 · {model}', '已自动切换 · {model}'],

  // Stage names
  stage_pictures: ['그림 읽기', 'Reading pictures', '画像の読み取り', '读取图片'],
  stage_brief: ['모드팩 파악', 'Reading pack', 'Modpack 把握', '分析整合包'],
  stage_terms: ['용어 정리', 'Settling terms', '用語の整理', '统一术语'],
  stage_translate: ['번역', 'Translating', '翻訳', '翻译'],
  stage_review: ['검수', 'Reviewing', '確認・校正', '审校'],
  stage_redo: ['다듬기', 'Polishing', '仕上げ直し', '润色重译'],
  stage_place: ['게임에 넣기', 'Applying to game', 'ゲームに入れる', '应用到游戏'],
  stage_share: ['moru.gg 나누기', 'Sharing on moru.gg', 'moru.gg 共有', '分享到 moru.gg'],

  // Fix categories
  fix_format: ['서식', 'Format', '書式', '格式'],
  fix_terminology: ['용어', 'Term', '用語', '术语'],
  fix_style: ['말투', 'Tone', '文体', '语气'],
  fix_translation: ['뜻', 'Meaning', '訳文', '译意'],

  // Needs-you headlines & CTAs (cause + one next step, zero reassurance)
  need_sign_in_title: ['AI 로그인이 만료됐어요', 'AI sign-in expired', 'AI のログイン切れ', 'AI 登录已过期'],
  need_sign_in_sub: ['다시 로그인 · 이어서 진행', 'Sign in again to resume', '再ログインして再開', '重新登录以继续'],
  need_credit_title: ['AI 크레딧이 부족해요', 'Out of AI credit', 'AI クレジット不足', 'AI 余额不足'],
  need_credit_sub: ['충전 또는 다른 AI 선택', 'Top up or switch AI', 'チャージまたは別の AI', '充值或切换其他 AI'],
  need_approval_title: ['남은 번역을 계속할까요?', 'Approve remaining cost?', '残りの翻訳を続けますか？', '确认剩余翻译费用？'],
  need_approval_sub: ['남은 {lines}줄 · 비용 확인 필요', '{lines} {lines|line|lines} left · confirm cost', '残り {lines} 行 · 費用を確認', '剩余 {lines} 行 · 需确认费用'],
  need_budget_title: ['예산 상한에 닿았어요', 'Spending limit reached', '上限金額に到達', '已达预算上限'],
  need_budget_sub: ['남은 {lines}줄 계속 여부 선택', '{lines} {lines|line|lines} left', '残り {lines} 行', '剩余 {lines} 行'],
  need_folder_title: ['모드팩 폴더를 찾지 못했어요', 'Modpack folder not found', 'Modpack フォルダー未検出', '找不到整合包文件夹'],
  need_folder_sub: ['폴더 이동 · 위치 다시 지정', 'Folder moved · relocate', '移動済み · 再指定', '文件夹已移动 · 重新定位'],
  need_map_pack_title: ['고른 리소스팩을 찾지 못했어요', 'Resource pack not found', 'リソースパック未検出', '找不到所选资源包'],
  need_map_pack_sub: ['파일 이동 · 리소스팩 다시 지정', 'File moved · relocate pack', '移動済み · 再指定', '文件已移动 · 重新定位'],
  need_disk_title: ['저장 공간이 부족해요', 'Disk space full', '空き容量不足', '磁盘空间不足'],
  need_disk_sub: ['공간 확보 뒤 재개', 'Free space then resume', '空き容量を確保して再開', '释放空间后继续'],
  need_version_title: ['모드팩 버전이 바뀌었어요', 'Modpack version changed', 'Modpack バージョン変更', '整合包版本已变更'],
  need_version_sub: ['변경 파일 재확인 필요', 'Re-check updated files', '変更ファイルを再確認', '需重新检查变动文件'],
  need_model_title: ['쓰던 AI를 찾을 수 없어요', 'AI unavailable', 'AI が見つかりません', '原 AI 不可用'],
  need_model_sub: ['다른 AI 선택 후 재개', 'Pick another AI to resume', '別の AI を選択して再開', '选择其他 AI 继续'],
  need_nothing_title: ['더 번역할 줄이 없어요', 'Nothing left to translate', '翻訳する行がありません', '已无可翻译行'],
  need_nothing_sub: ['다른 모드팩 선택', 'Pick another pack', '別の Modpack を選択', '选择其他整合包'],
  need_batch_title: ['배치 요청이 거절됐어요', 'Batch request refused', 'バッチリクエスト拒否', '批量请求被拒绝'],
  need_batch_sub: ['일반 방식으로 재개', 'Resume in standard mode', '通常モードで再開', '以常规模式继续'],
  need_trouble_title: ['오류가 반복돼 멈췄어요', 'Paused after repeated errors', 'エラーが続き停止', '连续出错已暂停'],
  need_trouble_sub: ['진행분 저장됨 · 다시 시도', 'Progress saved · retry', '進行分は保存済み · 再試行', '进度已保存 · 重试'],
  fix_see_price: ['확인하고 이어서 번역', 'Confirm and continue', '確認して続ける', '确认并继续'],
  fix_sign_in: ['다시 로그인하기', 'Sign in again', 'もう一度ログイン', '重新登录'],
  fix_top_up: ['충전 페이지 열기', 'Open top-up page', 'チャージページを開く', '打开充值页面'],
  fix_choose_ai: ['다른 AI 고르기', 'Choose another AI', '別の AI を選ぶ', '选择其他 AI'],
  fix_find_folder: ['폴더 다시 찾기', 'Locate folder', 'フォルダーを探す', '重新定位文件夹'],
  fix_find_pack: ['리소스팩 다시 찾기', 'Locate resource pack', 'リソースパックを探す', '重新定位资源包'],
  fix_check_again: ['다시 확인하기', 'Check pack again', 'もう一度確認', '重新检查'],
  fix_resume: ['이어서 번역', 'Resume translation', '翻訳を再開', '继续翻译'],
  fix_other_pack: ['다른 모드팩 고르기', 'Choose another pack', '別の Modpack を選ぶ', '选择其他整合包'],

  // Step 5 — Done
  doneTitle: ['번역이 끝났어요', 'Translation complete', '翻訳が終わりました', '翻译已完成'],
  doneMapTitle: ['맵 번역이 끝났어요', 'Map translation complete', 'マップの翻訳が終わりました', '地图翻译已完成'],
  doneRunningTitle: ['게임이 닫히면 바로 넣을게요', 'Waiting for the game to close', 'ゲームが閉じたらすぐ入れます', '等待游戏关闭后自动应用'],
  doneUnsureTitle: ['게임이 꺼져 있는지 확인해 주세요', 'Check if Minecraft is closed', 'ゲームが閉じているか確認してください', '请确认游戏是否已关闭'],
  donePartialTitle: ['{n}줄이 원문으로 남았어요', '{n} {n|line|lines} stayed in the source language', '{n} 行が原文のまま残りました', '有 {n} 行保留了原文'],
  doneV20Title: ['moru 2.0에서 번역한 모드팩이에요', 'Translated with moru 2.0', 'moru 2.0 で翻訳した Modpack です', '这是用 moru 2.0 翻译的整合包'],
  doneFailedPlaceTitle: ['번역은 끝났지만 게임에 넣지 못했어요', 'Translated, but could not apply to the game', '翻訳は完了しましたがゲームに入れられませんでした', '翻译已完成，但未能应用到游戏'],
  doneTakenOutTitle: ['게임에서 번역을 빼 두었어요', 'Removed from the game', 'ゲームから翻訳を外しました', '已从游戏中移除译文'],
  ctaLaunchGame: ['게임 켜기', 'Launch game', 'ゲームを起動', '启动游戏'],
  ctaOpenLauncher: ['{launcher} 열기', 'Open {launcher}', '{launcher} を開く', '打开 {launcher}'],
  ctaOtherPack: ['다른 모드팩 번역하기', 'Translate another pack', '別の Modpack を翻訳', '翻译其他整合包'],
  ctaOpenMapFolder: ['맵 폴더 열기', 'Open map folder', 'マップフォルダーを開く', '打开地图文件夹'],
  ctaSaveZip: ['ZIP으로 저장', 'Save as ZIP', 'ZIP で保存', '保存为 ZIP'],
  ctaSavePack: ['리소스팩만 저장', 'Save resource pack only', 'リソースパックだけ保存', '仅保存资源包'],
  packSaved: ['리소스팩을 저장했어요', 'Resource pack saved', 'リソースパックを保存しました', '已保存资源包'],
  packOnlyLabel: ['원본 맵 그대로 · 서버에서도', 'Untouched map · works on servers', '元のマップのまま・サーバーでも', '不改原地图 · 服务器可用'],
  packOnlyCoverage: ['{total}줄 중 {covered}줄', '{covered} of {total} {total|line|lines}', '{total} 行中 {covered} 行', '共 {total} 行中 {covered} 行'],
  ctaApplyGameNow: ['게임에 지금 넣기', 'Apply to game now', '今すぐゲームに入れる', '立即应用到游戏'],
  ctaGameIsClosed: ['게임 껐어요 · 지금 넣기', 'Game is closed · apply now', 'ゲームを閉じた · 今すぐ入れる', '已关闭游戏 · 立即应用'],
  ctaRetryLeft: ['원문 {n}줄 다시 번역', 'Retry {n} source {n|line|lines}', '原文の {n} 行を再翻訳', '重译 {n} 行原文'],
  ctaReviewAll: ['전체 한 번에 검수하기', 'Review entire pack', '全体をまとめて校正', '一键全文审校'],
  ctaOpenReview: ['검수하기', 'Review lines', '校正する', '审校译文'],
  ctaManualExport: ['파일 직접 내보내기', 'Export files', 'ファイルを書き出す', '手动导出文件'],
  ctaTakeOut: ['게임에서 빼기', 'Remove from game', 'ゲームから外す', '从游戏中移除'],
  ctaOpenFolder: ['폴더 열기', 'Open folder', 'フォルダーを開く', '打开文件夹'],
  placeAppliedFact: ['게임 적용됨 · {pack}', 'In game · {pack}', 'ゲーム適用済み · {pack}', '已应用到游戏 · {pack}'],
  placeAppliedPlain: ['게임 적용됨', 'In game', 'ゲーム適用済み', '已应用到游戏'],
  placeManualDatapack: ['데이터팩 수동 복사 필요', 'Copy datapack to world folder manually', 'データパックは手動コピーが必要', '数据包需手动放入世界文件夹'],
  placeWaitGame: ['게임 종료 시 자동 적용', 'Applies when game closes', 'ゲーム終了後に自動適用', '关闭游戏后自动应用'],
  placeWaitUnsure: ['게임 종료 확인 필요', 'Confirm game is closed', 'ゲーム終了を確認', '需确认游戏已关闭'],
  mapCopySaved: ['사본 위치 · {dir}', 'Copy saved · {dir}', 'コピー先 · {dir}', '副本位置 · {dir}'],
  donePreviewTitle: ['번역 미리보기', 'Sample lines', '翻訳プレビュー', '译文预览'],
  donePictureTitle: ['번역한 그림', 'Translated picture', '翻訳した画像', '译后图片'],
  picturesUnreadTitle: ['그림 {n}장은 원본 그대로', '{n} {n|picture stays|pictures stay} as original', '画像 {n} 枚はそのまま', '{n} 张图片保留原样'],
  picturesUnreadBlind: ['지금 AI는 그림을 못 봐요', 'This AI can’t see pictures', '今の AI は画像を見られません', '当前 AI 无法查看图片'],
  picturesVisionHint: ['ChatGPT · Claude · Gemini 연결은 그림을 읽어요', 'ChatGPT, Claude & Gemini connections read pictures', 'ChatGPT・Claude・Gemini 接続は画像を読めます', 'ChatGPT、Claude、Gemini 连接可读取图片'],
  ctaReadPictures: ['그림 다시 시도', 'Retry pictures', '画像をやり直す', '重试图片'],
  ctaChangeAi: ['AI 바꾸기', 'Change AI', 'AI を変える', '更换 AI'],
  statLines: ['번역한 줄', 'Translated', '翻訳行', '已译'],
  statPictures: ['번역한 그림', 'Pictures', '翻訳画像', '译后图片'],
  statReviewed: ['검수한 줄', 'Reviewed', '校正済み', '已审校'],
  statCorrected: ['고친 표현', 'Refined', '修正', '优化'],
  statTerms: ['통일된 용어', 'Unified terms', '統一用語', '统一术语'],
  statLeft: ['원문 유지', 'Kept original', '原文維持', '保留原文'],
  v20ReviewCardTitle: ['한 번에 전체 검수', 'Full-pack review', '全体をまとめて校正', '整包全面审校'],
  retryingProgress: ['원문 {done} / {total}줄 재번역 중…', 'Retrying {done} / {total}…', '原文 {done} / {total} 行を再翻訳中…', '重译中 {done} / {total}…'],
  retryingFixed: ['{n}줄 새로 번역됨', '{n} {n|line|lines} translated', '{n} 行を新しく翻訳', '新翻译 {n} 行'],
  shareDoneTitle: ['moru.gg 공유됨', 'Shared on moru.gg', 'moru.gg 共有済み', '已分享到 moru.gg'],
  shareOpenSite: ['moru.gg 열기', 'Open moru.gg', 'moru.gg を開く', '打开 moru.gg'],
  shareCopyLink: ['링크 복사', 'Copy link', 'リンクをコピー', '复制链接'],
  shareCopied: ['링크 복사됨', 'Link copied', 'コピーしました', '已复制链接'],
  shareWaitOffline: ['오프라인 · 연결 시 자동 공유', 'Offline · shares when online', 'オフライン · 接続後に自動共有', '离线 · 联网后自动分享'],
  shareRetryNow: ['지금 다시 시도', 'Try now', '今すぐ再試行', '立即重试'],
  shareOffTitle: ['moru.gg 미공유', 'Not shared yet', 'moru.gg 未共有', '尚未分享'],
  shareNow: ['지금 나누기', 'Share now', '今すぐ共有', '立即分享'],
  shareUnnamedTitle: ['공유할 모드팩 이름 입력', 'Name pack to share', '共有する Modpack 名', '填写共享整合包名称'],
  shareUnnamedPlaceholder: ['예: Hollow Era II', 'e.g. Hollow Era II', '例: Hollow Era II', '例如：Hollow Era II'],
  shareWithName: ['이 이름으로 나누기', 'Save & share', 'この名前で共有', '保存并分享'],
  shareFailedTitle: ['moru.gg 공유 실패', 'Share failed', 'moru.gg 共有失敗', '分享失败'],
  spentFinal: ['{about} (US{usd})', 'US{usd}', '{about} (US{usd})', '{about} (US{usd})'],
  spentPlan: ['구독 한도 · 추가 비용 없음', 'Plan limit · no extra cost', 'プラン枠 · 追加費用なし', '订阅额度 · 无额外费用'],
  spentFree: ['무료 · 로컬', 'Free · local', '無料 · ローカル', '免费 · 本机'],

  // Chat drawer
  chatTitle: ['말로 시키기', 'Ask moru', '言葉で頼む', '对话操作'],
  chatPlaceholder: ['예: All the Sky 번역해 줘', 'e.g. Translate All the Sky', '例: All the Sky を翻訳して', '例如：帮我翻译 All the Sky'],
  chatEmptyHint: ['모드팩 이름 · 명령 입력', 'Pack name or command', 'Modpack 名 · コマンド', '输入整合包名称或指令'],
  chatOpenScreen: ['화면 열기', 'Open screen', '画面を開く', '打开界面'],
  chatStartWithPrice: ['{price} (최대 US{cap}) · 번역 시작', '{price} (cap US{cap}) · Start', '{price} (上限 US{cap}) · 翻訳開始', '{price} (上限 US{cap}) · 开始翻译'],
  chatStartUnpriced: ['단가 미확인 · 번역 시작', 'Price unknown · Start', '単価不明 · 翻訳開始', '单价未知 · 开始翻译'],
  chatRefusedRunning: ['다른 번역 진행 중', 'Another run is active', '別の翻訳が進行中', '已有其他翻译进行中'],
  chatRefusedOne: ['메시지당 번역 1건 제한', 'One run per message', '1 メッセージ 1 件まで', '每条消息仅限 1 个任务'],
  chatRefusedOther: ['다른 모드팩 요청으로 취소됨', 'Points to another pack', '別の Modpack のため中止', '指向其他整合包，未启动'],
  chatOpenActive: ['진행 중인 작업 열기', 'Open active job', '進行中の作業を開く', '打开当前任务'],
  chatCancelled: ['취소됨', 'Cancelled', 'キャンセル済み', '已取消'],

  // Past work drawer & Delete modal
  historyEmpty: ['지난 작업 없음', 'No past jobs', '過去の作業なし', '无历史任务'],
  historySearch: ['작업 검색', 'Search jobs', '作業を検索', '搜索任务'],
  deleteModalTitle: ['이 작업을 지울까요?', 'Delete this job?', 'この作業を削除しますか？', '要删除这个任务吗？'],
  deleteModalKeep: ['유지 · 게임 번역 · 번역 메모리', 'Kept · in-game files · translation memory', '保持 · ゲーム内翻訳 · 翻訳メモリ', '保留 · 游戏内译文 · 翻译记忆库'],
  deleteModalDrop: ['삭제 · 작업 기록 · 검수 이력 · 캐시', 'Removed · history · review log · cache', '削除 · 作業記録 · 校正履歴 · キャッシュ', '删除 · 任务记录 · 审校历史 · 缓存'],
  deleteConfirmBtn: ['작업 삭제', 'Delete job', '作業を削除', '删除任务'],
  deleteBlockedRunning: ['진행 중 · 먼저 중지 필요', 'Running · stop first', '進行中 · 先に停止', '运行中 · 需先停止'],
  deleteBlockedApplied: ['게임 적용 중 · 먼저 빼기 필요', 'In game · remove first', '適用中 · 先に外す', '应用中 · 需先移除'],

  // Job statuses
  job_queued: ['대기 중', 'Queued', '待機中', '排队中'],
  job_running: ['번역 중', 'Translating', '翻訳中', '翻译中'],
  job_waiting: ['잠시 대기', 'Waiting', '一時待機', '等待恢复'],
  job_paused: ['일시정지', 'Paused', '一時停止', '已暂停'],
  job_needs: ['확인 필요', 'Needs you', '確認が必要', '需要确认'],
  job_finishing: ['마무리 중', 'Finishing', '仕上げ中', '收尾中'],
  job_done: ['완료', 'Done', '完了', '已完成'],
  job_stopped: ['중단됨', 'Stopped', '中断', '已停止'],

  // Settings structure (4 basic + 3 advanced)
  setGroupBasic: ['기본', 'Essentials', '基本', '常用'],
  setGroupAdv: ['고급', 'Advanced', '詳細', '高级'],
  setNavGeneral: ['일반 · 화면', 'General & look', '一般・表示', '常规与外观'],
  setNavAi: ['AI 연결', 'AI connections', 'AI 接続', 'AI 连接'],
  setNavShare: ['나누기 · moru.gg', 'Sharing · moru.gg', '共有・moru.gg', '分享 · moru.gg'],
  setNavGlossary: ['내 용어집', 'My glossary', 'マイ用語集', '我的术语表'],
  setNavModels: ['모델 역할', 'Model roles', 'モデル役割', '模型角色'],
  setNavTranslation: ['번역 세부', 'Translation tuning', '翻訳の詳細', '翻译细项'],
  setNavStorage: ['런처 · 저장소', 'Launchers & storage', 'ランチャー・保存先', '启动器与存储'],
  setShareMods: ['모드별 번역팩도 함께 나누기', 'Also share per-mod packs', 'Mod ごとの翻訳パックも共有', '同时分享各模组独立译包'],
  setNotify: ['끝나면 알림', 'Notify when done', '終わったら通知', '完成后通知'],
  setAutoApply: ['번역이 끝나면 게임에 넣기', 'Put finished translations into the game', '翻訳が終わったらゲームに入れる', '翻译完成后放入游戏'],
  setData: ['저장된 번역', 'Saved translations', '保存した翻訳', '已保存的翻译'],
  setCache: ['검사 캐시', 'Check cache', 'チェックのキャッシュ', '检查缓存'],
  setClearCache: ['비우기', 'Clear', '消去', '清空'],
  setOpenData: ['폴더 열기', 'Open folder', 'フォルダーを開く', '打开文件夹'],
  setVersion: ['앱 버전', 'App version', 'アプリバージョン', '应用版本'],
  setInitialSetup: ['처음 설정', 'Initial setup', '初期設定', '初始设置'],
  setReopen: ['다시 열기', 'Reopen', 'もう一度開く', '重新打开'],
  setAbout: ['정보', 'About', 'このアプリについて', '关于'],
  setOpenToolbox: ['도구 모음', 'Toolbox', 'ツールボックス', '工具箱'],

  // Review desk additions
  revTabFocus: ['확인할 줄', 'Needs a look', '要確認', '待核对'],
  revTabTable: ['전체 표', 'All lines', '一覧表', '全部表格'],
  revTabMap: ['맵 장면', 'Map scenes', 'マップ場面', '地图场景'],
  revTabMapPictures: ['그림', 'Pictures', '画像', '图片'],
  revSideTerms: ['용어', 'Terms', '用語', '术语'],
  revSideFixes: ['교정', 'Fixes', '校正提案', '审校建议'],
  revSideHistory: ['기록', 'History', '履歴', '历史'],
  revAllMods: ['모든 파일 · 모드', 'All files & mods', 'すべてのファイル', '所有文件与模组'],
  revAllKinds: ['모든 종류', 'All kinds', 'すべての種類', '所有类型'],
  revWithheld: ['원문 유지', 'Kept original', '原文維持', '保留原文'],
  revPrevLine: ['이전 줄', 'Prev', '前の行', '上一行'],
  revNextLine: ['다음 줄', 'Next', '次の行', '下一行'],
  revLeftCount: ['남은 {n}줄', '{n} left', '残り {n} 行', '剩余 {n} 行'],
  revKeepAsIs: ['그대로 두기', 'Keep as is', 'そのままにする', '保持原样'],
  revEditLine: ['고치기', 'Edit', '直す', '修改'],
  revSaveNext: ['저장하고 다음', 'Save & next', '保存して次へ', '保存并下一条'],
  revSkip: ['건너뛰기', 'Skip', 'スキップ', '跳过'],
  revAllChecked: ['확인할 줄을 모두 살펴봤어요', 'All flagged lines checked', '確認する行はすべて完了しました', '待核对行已全部处理'],
  revAllCheckedSub: ['전체 표에서 모든 번역 줄 확인 가능', 'Browse all lines in the table', '一覧表ですべての行を確認できます', '可在全部表格中浏览所有译文'],
  revFocusHint: ['K 그대로 · E 고치기 · ←→ 이동 · Ctrl+Z 되돌리기', 'K keep · E edit · ←→ move · Ctrl+Z undo', 'K そのまま · E 直す · ←→ 移動 · Ctrl+Z 戻す', 'K 保持 · E 修改 · ←→ 切换 · Ctrl+Z 撤销'],
  revKeyboardHint: ['↑↓ 이동 · Enter 편집 · Ctrl+Z 되돌리기', '↑↓ move · Enter edit · Ctrl+Z undo', '↑↓ 移動 · Enter 編集 · Ctrl+Z 戻す', '↑↓ 移动 · Enter 编辑 · Ctrl+Z 撤销'],
  revPicturesHint: ['Enter 적용 · 그림 누르고 있으면 원본 · Ctrl+Z 되돌리기', 'Enter apply · Hold picture for original · Ctrl+Z undo', 'Enter 適用 · 長押しで原本 · Ctrl+Z 戻す', 'Enter 应用 · 按住图片看原图 · Ctrl+Z 撤销'],
  revMapHint: ['입력하는 대로 미리보기 · 누르고 있으면 원본 · Ctrl+Z 되돌리기', 'Live preview as you type · Hold for original · Ctrl+Z undo', '入力に合わせてプレビュー · 長押しで原文 · Ctrl+Z 戻す', '输入即时预览 · 按住查看原文 · Ctrl+Z 撤销'],
  revMatchedTerms: ['이 줄의 용어', 'Terms in this line', 'この行の用語', '此行术语'],
  revNoMatchedTerms: ['겹치는 용어 없음', 'No matching terms', '一致する用語なし', '无匹配术语'],

  // Work detail / Run log
  detailTabLanes: ['진행 레인', 'Active lanes', '進行レーン', '实时通道'],
  detailTabLog: ['실행 로그', 'Run log', '実行ログ', '运行日志'],
  detailTabTerms: ['용어 대화', 'Term chat', '用語の会話', '术语讨论'],
  logFilterAll: ['전체', 'All', 'すべて', '全部'],
  logFilterStage: ['단계', 'Stages', '段階', '阶段'],
  logFilterBatch: ['배치', 'Batches', 'バッチ', '批次'],
  logFilterWarn: ['경고 · 오류', 'Warnings', '警告・エラー', '警告与错误'],
  logSave: ['로그 파일 저장', 'Save log file', 'ログを保存', '保存日志文件'],

  // Problem codes (what happened + what to do)
  prob_key_refused: ['API 키가 거절됐어요. 키를 다시 복사해 입력해 주세요.', 'The API key was refused. Check the key and try again.', 'API キーが拒否されました。キーを確認してもう一度入力してください。', 'API 密钥被拒绝。请核对密钥后重新输入。'],
  prob_folder_gone: ['모드팩 폴더가 사라졌거나 옮겨졌어요. 폴더를 다시 골라 주세요.', 'The modpack folder is gone or moved. Choose the folder again.', 'Modpack フォルダーが移動または削除されました。選び直してください。', '整合包文件夹已移动或不存在。请重新选择文件夹。'],
  prob_unreadable: ['이 폴더를 읽을 권한이 없어요. 권한을 확인하거나 다른 폴더를 지정해 주세요.', 'Permission denied when reading this folder. Check permissions or pick another path.', 'このフォルダーの読み取り権限がありません。権限を確認するか別の場所を指定してください。', '没有读取该文件夹的权限。请检查权限或指定其他目录。'],
  prob_apply: ['게임 설정 파일을 쓰지 못했어요. 마인크래프트를 닫고 다시 시도해 주세요.', 'Could not write the game files. Close Minecraft and try again.', 'ゲームの設定ファイルを書き込めませんでした。Minecraft を閉じてから再試行してください。', '无法写入游戏文件。请关闭 Minecraft 后重试。'],
  prob_limit: ['AI 사용량 한도에 닿았어요. 한도가 풀릴 때까지 기다리거나 다른 AI로 이어서 할 수 있어요.', 'Reached the AI usage limit. Wait for it to lift or switch to another AI.', 'AI の利用上限に達しました。解除を待つか別の AI で続けられます。', '已达到 AI 使用限额。可等待恢复或切换其他 AI。'],
  prob_network: ['인터넷에 연결되지 않았어요. 연결이 돌아오면 자동으로 이어서 해요.', 'No network connection. It will continue automatically once online.', 'ネットワークに接続できません。つながると自動で再開します。', '网络连接中断。恢复联网后会自动继续。'],
  prob_retry: ['일시적인 응답 오류가 있었어요. 잠시 뒤 자동으로 다시 시도해요.', 'Temporary provider error. Will try again automatically shortly.', '一時的な応答エラーがありました。まもなく自動で再試行します。', '提供商暂时响应异常，稍后会自动重试。'],
  prob_generic: ['작업을 마치지 못했어요. 잠시 뒤 다시 시도해 주세요.', 'Could not finish that step. Try again shortly.', '処理を完了できませんでした。しばらくしてから再試行してください。', '操作未能完成。请稍后重试。'],
  rawDetails: ['오류 원문 보기', 'Show technical details', 'エラーの詳細を見る', '查看错误详情'],

  // Time formatting helpers
  timeNow: ['방금', 'just now', 'たった今', '刚刚'],
  timeMinAgo: ['{n}분 전', '{n}m ago', '{n}分前', '{n}分钟前'],
  timeHourAgo: ['{n}시간 전', '{n}h ago', '{n}時間前', '{n}小时前'],
  timeDayAgo: ['{n}일 전', '{n}d ago', '{n}日前', '{n}天前'],
} satisfies Record<string, Entry>;

export type FlowKey = keyof typeof words;
export type FlowCopy = Record<FlowKey, string>;

export function flowCopy(locale: Locale): FlowCopy {
  const idx = col[locale] ?? 0;
  return Object.fromEntries(Object.entries(words).map(([k, v]) => [k, v[idx]])) as FlowCopy;
}

/** `{n}` is what `vars` has for it, `{n|line|lines}` the word for one of it or for any other number. */
export function fmt(template: string, vars: Record<string, string | number>): string {
  return template.replace(/\{(\w+)(?:\|([^|}]*)\|([^}]*))?\}/g, (whole, name: string, one?: string, other = '') => {
    const value = vars[name];
    if (value === undefined) return whole;
    return one === undefined ? String(value) : String(value) === '1' ? one : other;
  });
}

/** Whether `name`, the way Koreans read it, ends in a consonant (including ㄹ when `includeRieul` is true). */
function hasBatchim(name: string, includeRieul: boolean): boolean {
  const word = /[\p{L}\p{N}]+(?=[^\p{L}\p{N}]*$)/u.exec(name)?.[0] ?? '';
  const end = word.at(-1) ?? '';
  const syllable = end.charCodeAt(0) - 0xac00;
  if (syllable >= 0 && syllable <= 0xd7a3 - 0xac00) {
    const jong = syllable % 28;
    return includeRieul ? jong !== 0 : jong !== 0 && jong !== 8;
  }
  // 영, 일, 삼, 육, 칠, 팔 (일·칠·팔 end in ㄹ).
  if (/\d/.test(end)) return (includeRieul ? '013678' : '036').includes(end);
  // Spelled out: 엘, 엠, 엔, 알 (엘·알 end in ㄹ).
  if (/[A-Z]{2}$/.test(word)) return (includeRieul ? 'LMNR' : 'MN').includes(end);
  // Sol, Mistral, Google end in ㄹ; 그록, 소넷, 팀 end in other consonants.
  if (includeRieul && /(?:l|[bcdfghjklmnpqrstvwxyz]le)$/i.test(word)) return true;
  return /(?:[mn]|ng|(?:^|[^aeiou])[aeiouy](?:[kptb]|ck))$/i.test(word);
}

/** `name` with 로 or 으로 after it in Korean; the other languages need nothing. */
export function withInstrument(name: string, locale: Locale): string {
  return locale === 'ko' && name ? `${name}${hasBatchim(name, false) ? '으로' : '로'}` : name;
}

/** `name` with 이 or 가 after it in Korean; the other languages need nothing. */
export function withSubject(name: string, locale: Locale): string {
  return locale === 'ko' && name ? `${name}${hasBatchim(name, true) ? '이' : '가'}` : name;
}

export function stageLabel(id: StageId, t: FlowCopy): string {
  return t[`stage_${id}`];
}

export function fixCategoryLabel(category: FixCategory, t: FlowCopy): string {
  return t[`fix_${category}`];
}

export function jobStatusLabel(status: JobStatus, t: FlowCopy): string {
  return t[`job_${status}`];
}

/** A job in a word or two: what it waits for, when it waits. */
export function jobLabel({ status, need, waits, hold }: Pick<JobCard, 'status' | 'need' | 'waits' | 'hold'>, t: FlowCopy): string {
  return need ? t[`waits_${need}`] : waits ? t[`waits_${waits}`] : hold ? t[`hold_${hold}`] : jobStatusLabel(status, t);
}

export function packStateLabel({ state, applied, job }: Pick<PackRow, 'state' | 'applied' | 'job'>, t: FlowCopy): string {
  if (state === 'open' && job) return jobLabel(job, t);
  if (job?.hold) return t[`hold_${job.hold}`];
  if (state === 'shared') return t.stateShared;
  if (state === 'updated') return t.stateUpdatedPlain;
  if (state === 'translated') return applied ? t.stateApplied : t.stateTranslated;
  return t.stateNew;
}

export function needCopy(need: JobNeed, t: FlowCopy): { title: string; sub: string } {
  return { title: t[`need_${need}_title`], sub: t[`need_${need}_sub`] };
}

export function fixLabel(fix: 'see_price' | 'sign_in' | 'top_up' | 'choose_ai' | 'find_folder' | 'find_pack' | 'check_again' | 'resume' | 'other_pack', t: FlowCopy): string {
  return t[`fix_${fix}`];
}

const problemMap: Record<string, FlowKey> = {
  ...problemKeys,
  'key-refused': 'prob_key_refused',
  'folder-gone': 'prob_folder_gone',
  unreadable: 'prob_unreadable',
  apply: 'prob_apply',
  limit: 'prob_limit',
  network: 'prob_network',
  retry: 'prob_retry',
};

/** `detail`: the raw text, `code: words`, where the words name the file it is about. */
export function problemText(code: string, t: FlowCopy, detail = ''): string {
  const key = problemMap[code] ?? (code.startsWith('signin-') ? 'prob_signin' : 'prob_generic');
  return fmt(t[key], { file: detail.replace(`${code}: `, '') });
}

export function signInCauseText(cause: SignInCause | null, t: FlowCopy, baseCopy: Record<string, string>): string {
  if (!cause) return t.connectFailedTitle;
  const map: Partial<Record<SignInCause, string>> = {
    denied: baseCopy.signInDenied,
    'timed-out': baseCopy.signInTimedOut,
    cancelled: baseCopy.signInCancelled,
    browser: baseCopy.signInNoBrowser,
    'in-use': baseCopy.signInInUse,
    keychain: baseCopy.signInKeychain,
    storage: baseCopy.signInStorage,
    network: baseCopy.signInNetwork,
    unverified: baseCopy.signInUnverified,
    clock: baseCopy.signInClock,
    'not-eligible': baseCopy.signInNotEligible,
    model: baseCopy.signInModel,
    'wrong-account': baseCopy.signInWrongAccount,
    expired: baseCopy.signInExpired,
    consent: baseCopy.signInConsent,
    changed: baseCopy.signInChanged,
    busy: baseCopy.signInBusy,
    unrevoked: baseCopy.signInUnrevoked,
  };
  return map[cause] ?? t.connectFailedTitle;
}

export function kindLabel(kind: TextKind, baseCopy: Record<string, string>): string {
  const map: Record<TextKind, string> = {
    language: baseCopy.kindLanguage ?? kind,
    quests: baseCopy.kindQuests ?? kind,
    books: baseCopy.kindBooks ?? kind,
    scripts: baseCopy.kindScripts ?? kind,
    menus: baseCopy.kindMenus ?? kind,
    data: baseCopy.kindData ?? kind,
    world: baseCopy.kindWorld ?? kind,
    pictures: baseCopy.kindPictures ?? kind,
  };
  return map[kind];
}

export function aiDisplayName(provider: string, t: FlowCopy, fallbackName: (id: string) => string): string {
  if (provider === 'claude-code') return t.claudeCodeName;
  if (provider === 'openai-codex') return t.codexName;
  return fallbackName(provider);
}
