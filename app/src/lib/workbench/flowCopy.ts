import type { Locale, SignInCause, TextKind, JobNeed } from './ipc';
import type { FixCategory, FollowUp, JobStatus, PackState, StageId } from './flow';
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
  connectLooking: ['이 컴퓨터에 연결된 AI를 찾고 있어요', 'Looking for AIs already set up on this computer', 'このコンピューターで使える AI を探しています', '正在查找此电脑上已连接的 AI'],
  connectReadySub: ['이미 연결된 AI로 바로 시작할 수 있어요', 'Start right away with an AI that is already ready', '接続済みの AI ですぐ始められます', '可直接用已就绪的 AI 开始'],
  connectOrgSub: ['조직 계정으로 연결돼 있어 사용량에 따라 과금돼요', 'Signed in to an organization account billed by usage', '組織アカウントで接続されており、使用量に応じて課金されます', '已登录组织账户，将按用量计费'],
  connectNoneSub: ['로그인 한 번이나 API 키로 바로 연결할 수 있어요', 'Sign in once or connect with an API key', 'ログインまたは API キーですぐに接続できます', '登录一次或输入 API 密钥即可连接'],
  connectLocalSub: ['추가 비용 없이 내 컴퓨터에서 바로 번역할 수 있어요', 'Translate on this computer at no extra cost', '追加費用なしでお使いのコンピューターで翻訳できます', '可在本机免费翻译，无额外费用'],
  connectBrowserTitle: ['브라우저에서 로그인을 마쳐 주세요', 'Finish signing in in your browser', 'ブラウザでログインを完了してください', '请在浏览器中完成登录'],
  connectBrowserSub: ['로그인을 마치면 자동으로 돌아와요', 'You will return here automatically once done', '完了すると自動でこの画面に戻ります', '完成后会自动返回此界面'],
  connectCodeTitle: ['브라우저에 이 코드를 입력해 주세요', 'Enter this code in your browser', 'ブラウザにこのコードを入力してください', '请在浏览器中输入此代码'],
  connectCodeSub: ['로그인 페이지를 열고 아래 코드를 붙여 넣으세요', 'Open the sign-in page and paste the code below', 'ログインページを開き、下のコードを貼り付けてください', '打开登录页面并粘贴下方代码'],
  connectFailedTitle: ['로그인을 마치지 못했어요', 'Could not finish signing in', 'ログインを完了できませんでした', '未能完成登录'],
  connectPlanSmallTitle: ['이 요금제에서는 사용할 수 없어요', 'This plan is not eligible', 'このプランでは利用できません', '当前套餐无法使用此服务'],
  connectCancelledTitle: ['로그인을 취소했어요', 'Sign-in was cancelled', 'ログインをキャンセルしました', '已取消登录'],
  connectKeyTryingTitle: ['연결을 확인하고 있어요', 'Checking your connection', '接続を確認しています', '正在验证连接'],
  connectKeyRefusedTitle: ['키를 확인하지 못했어요', 'Could not verify the key', 'キーを確認できませんでした', '无法验证密钥'],
  startWithAi: ['{name} 시작', 'Start with {name}', '{name} で始める', '使用 {name} 开始'],
  useThisAi: ['이 AI 쓰기', 'Use this AI', 'この AI を使う', '使用此 AI'],
  signInWith: ['{name} 로그인', 'Sign in with {name}', '{name} でログイン', '登录 {name}'],
  signInByCode: ['코드로 로그인', 'Sign in with code', 'コードでログイン', '使用代码登录'],
  openCodeBrowser: ['브라우저에서 코드 입력', 'Open code page', 'ブラウザでコードを入力', '在浏览器输入代码'],
  copyCode: ['코드 복사', 'Copy code', 'コードをコピー', '复制代码'],
  codeCopied: ['코드를 복사했어요', 'Code copied', 'コードをコピーしました', '已复制代码'],
  retrySignIn: ['다시 로그인하기', 'Try signing in again', 'もう一度ログイン', '重新登录'],
  connectWithApiKey: ['API 키로 연결', 'Connect with API key', 'API キーで接続', '使用 API 密钥连接'],
  connectOtherWay: ['다른 AI 연결', 'Connect another AI', '別の AI を接続', '连接其他 AI'],
  connectCustomServer: ['직접 서버 주소 입력', 'Use custom server', 'カスタムサーバーを使う', '使用自定义服务器'],
  connectAndStart: ['연결하고 시작', 'Connect and start', '接続して開始', '连接并开始'],
  chooseLater: ['나중에 정할게요', 'Choose later', 'あとで決める', '稍后再说'],
  findAgain: ['다시 찾기', 'Check again', 'もう一度探す', '重新查找'],
  cancelSignIn: ['로그인 취소', 'Cancel sign-in', 'ログインをキャンセル', '取消登录'],
  aiPlanNote: ['추가 비용 없음 · 구독 한도 사용', 'No extra cost · uses plan limit', '追加費用なし · プラン枠を使用', '无额外费用 · 使用订阅额度'],
  aiOrgNote: ['{org} 조직 · 사용량별 과금', '{org} organization · pay per use', '{org} 組織 · 従量課金', '{org} 组织 · 按量计费'],
  aiKeyNote: ['사용량별 과금', 'Pay per use', '従量課金', '按量计费'],
  aiLocalNote: ['무료 · 내 컴퓨터에서 실행', 'Free · runs on this computer', '無料 · このコンピューターで実行', '免费 · 在本机运行'],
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
  packCount: ['{n}개', '{n}', '{n} 件', '{n} 个'],
  mapOrZip: ['맵 · ZIP', 'Map · ZIP', 'マップ · ZIP', '地图 · ZIP'],
  otherFolder: ['다른 폴더', 'Other folder', '別のフォルダー', '其他文件夹'],
  loadingPacks: ['설치된 모드팩을 찾고 있어요', 'Finding installed modpacks', 'インストール済みの Modpack を探しています', '正在查找已安装的整合包'],
  emptyPacksTitle: ['찾은 모드팩이 아직 없어요', 'No modpacks found yet', 'Modpack がまだ見つかりません', '尚未找到整合包'],
  emptyPacksSub: ['폴더나 맵을 직접 고르거나 런처 폴더를 알려 주세요', 'Pick a folder or map directly, or point to your launcher folder', 'フォルダーやマップを選ぶか、ランチャーフォルダーを指定してください', '可直接选择文件夹或地图，或指定启动器目录'],
  choosePackFolder: ['모드팩 폴더 고르기', 'Choose a modpack folder', 'Modpack フォルダーを選ぶ', '选择整合包文件夹'],
  searchPacks: ['모드팩 이름 검색', 'Search modpacks', 'Modpack を検索', '搜索整合包'],
  allLaunchers: ['전체', 'All', 'すべて', '全部'],
  viewRunning: ['보러 가기', 'Open', '見に行く', '查看进度'],
  viewFinished: ['확인하기', 'View result', '結果を見る', '查看结果'],
  finishedInBg: ['끝났어요', 'Finished', '完了しました', '已完成'],
  stateShared: ['moru.gg에 있음', 'On moru.gg', 'moru.gg にあり', 'moru.gg 已有'],
  stateUpdated: ['새 {n}줄', '{n} new lines', '新規 {n} 行', '新增 {n} 行'],
  stateUpdatedPlain: ['업데이트됨', 'Updated', '更新あり', '有更新'],
  stateTranslated: ['번역됨', 'Translated', '翻訳済み', '已翻译'],
  stateApplied: ['게임에 적용됨', 'In game', 'ゲームに適用済み', '已应用到游戏'],
  stateNew: ['번역 전', 'Not translated', '未翻訳', '未翻译'],
  ctaTakeShared: ['바로 받기', 'Get now', 'すぐ入手', '立即获取'],
  ctaUpdatePack: ['새 줄만 번역', 'Translate new', '新しい行だけ', '只译新增'],
  ctaTranslate: ['번역하기', 'Translate', '翻訳する', '开始翻译'],
  ctaOpenPack: ['열기', 'Open', '開く', '打开'],
  unreadableLauncher: ['{launcher} 폴더를 읽지 못했어요', 'Could not read the {launcher} folder', '{launcher} フォルダーを読み込めませんでした', '无法读取 {launcher} 文件夹'],
  pickFolderAgain: ['폴더 다시 고르기', 'Choose folder', 'フォルダーを選び直す', '重新选择文件夹'],
  resetFolder: ['기본 폴더로', 'Reset to default', '既定に戻す', '恢复默认'],
  openingPack: ['여는 중…', 'Opening…', '開いています…', '正在打开…'],
  v20BannerTitle: ['moru 2.1로 업데이트됐어요', 'Updated to moru 2.1', 'moru 2.1 にアップデートされました', '已更新至 moru 2.1'],
  v20BannerSub: ['예전 2.0 작업은 지난 작업에서 그대로 열 수 있고, 한 번에 전체 검수도 할 수 있어요', 'Your 2.0 jobs are in Past work and can be fully reviewed with one button', '2.0 の作業は過去の作業からそのまま開け、まとめて校正もできます', '旧版 2.0 任务保留在历史任务中，支持一键全文审校'],
  dismiss: ['닫기', 'Dismiss', '閉じる', '关闭'],
  pageInfo: ['{from}–{to} / {total}', '{from}–{to} of {total}', '{from}–{to} / {total}', '{from}–{to} / {total}'],
  mapPickerTitle: ['어떤 맵을 번역할까요?', 'Which map format do you have?', 'どの形式のマップを翻訳しますか？', '要翻译哪种格式的地图？'],
  mapFolderDesc: ['saves 안의 압축 풀린 월드 폴더', 'An extracted world folder inside saves', 'saves 内の展開済みワールドフォルダー', 'saves 目录下的已解压世界文件夹'],
  mapZipDesc: ['다운로드한 맵 .zip 파일 그대로', 'A downloaded map .zip archive as-is', 'ダウンロードしたマップの .zip そのまま', '直接选择下载的地图 .zip 压缩包'],

  // Step 2 — Check
  checkingTitle: ['모드팩을 살펴보고 있어요', 'Looking through the modpack', 'Modpack を確認しています', '正在检查整合包'],
  checkingFiles: ['파일 {done} / {total}', '{done} / {total} files', '{done} / {total} ファイル', '{done} / {total} 个文件'],
  checkingCounted: ['파일 {done}개 확인함', '{done} files checked', '{done} ファイル確認済み', '已检查 {done} 个文件'],
  sharedTitle: ['moru.gg에 이미 번역이 있어요', 'A translation is already on moru.gg', 'moru.gg に翻訳がすでにあります', 'moru.gg 上已有翻译'],
  sharedExact: ['같은 버전 ({version}) · 파일 {files}개 · {downloads}명 받음', 'Exact version ({version}) · {files} files · {downloads} downloads', '同じバージョン ({version}) · {files} ファイル · {downloads} 回入手', '版本完全一致 ({version}) · {files} 个文件 · {downloads} 次下载'],
  sharedOlder: ['이전 버전 ({version}) 번역 · 파일 {files}개', 'Earlier version ({version}) · {files} files', '前のバージョン ({version}) の翻訳 · {files} ファイル', '旧版本 ({version}) 译文 · {files} 个文件'],
  sharedCostFree: ['무료 · 몇 초 안에 게임에 바로 들어가요', 'Free · applied to your game in seconds', '無料 · 数秒でゲームに入ります', '免费 · 几秒内即可直接应用到游戏'],
  sharedInstead: ['직접 번역하면 {lines}줄을 보내야 해요', 'Translating it yourself would send {lines} lines', '自分で翻訳すると {lines} 行を送る必要があります', '自行翻译需要发送 {lines} 行'],
  takeSharedCta: ['바로 받아서 게임에 넣기', 'Get and apply to game', 'すぐ入手してゲームに入れる', '立即获取并应用到游戏'],
  takingDownload: ['번역팩을 받고 있어요', 'Downloading translation pack', '翻訳パックをダウンロードしています', '正在下载翻译包'],
  takingApplying: ['게임에 넣고 있어요', 'Applying to your game', 'ゲームに適用しています', '正在应用到游戏'],
  translateAnywayCta: ['직접 새로 번역하기', 'Translate from scratch instead', '自分で新しく翻訳する', '改为自己重新翻译'],
  nothingTranslatedTitle: ['이미 다 번역된 모드팩이에요', 'This modpack is already translated', 'この Modpack は翻訳済みです', '此整合包已全部翻译'],
  nothingExistingTitle: ['이미 선택한 언어가 들어 있어요', 'This pack already has that language', 'すでにその言語が含まれています', '此整合包已包含目标语言'],
  nothingEmptyTitle: ['번역할 글이 들어 있지 않아요', 'No translatable text was found', '翻訳できる文が見つかりませんでした', '未找到可翻译的文本'],
  nothingFacts: ['파일 {files}개 · {lines}줄 확인했어요', 'Checked {files} files · {lines} lines', '{files} ファイル · {lines} 行を確認しました', '已检查 {files} 个文件 · {lines} 行'],
  putInGameNow: ['게임에 넣기', 'Apply to game', 'ゲームに入れる', '应用到游戏'],
  openDoneJob: ['완료된 작업 보기', 'Open completed job', '完了した作業を開く', '查看已完成任务'],
  pickOtherPack: ['다른 모드팩 고르기', 'Choose another modpack', '別の Modpack を選ぶ', '选择其他整合包'],
  checkFailedTitle: ['모드팩을 읽지 못했어요', 'Could not read the modpack', 'Modpack を読み込めませんでした', '无法读取整合包'],
  checkAgain: ['다시 확인하기', 'Check again', 'もう一度確認', '重新检查'],

  // Step 3 — Start
  startTitleFresh: ['{lines}줄을 번역할까요?', 'Translate {lines} lines?', '{lines} 行を翻訳しますか？', '要翻译 {lines} 行吗？'],
  startTitleUpdated: ['새 {lines}줄만 번역할까요?', 'Translate {lines} new lines?', '新しい {lines} 行だけ翻訳しますか？', '只翻译新增的 {lines} 行吗？'],
  startTitleMap: ['맵에서 {lines}줄을 찾았어요', 'Found {lines} lines in this map', 'マップから {lines} 行見つかりました', '在地图中找到 {lines} 行文本'],
  startTitleNothing: ['번역할 줄이 남아 있지 않아요', 'No lines left to translate', '翻訳する行が残っていません', '没有剩余可翻译的行'],
  startTitleNoAi: ['번역할 AI를 먼저 연결해 주세요', 'Connect an AI first', '先に AI を接続してください', '请先连接一个 AI'],
  startCtaFresh: ['번역 시작', 'Start translation', '翻訳を始める', '开始翻译'],
  startCtaUpdated: ['새 {lines}줄 번역', 'Translate {lines} new lines', '新しい {lines} 行を翻訳', '翻译新增 {lines} 行'],
  startCtaMap: ['맵 번역 시작', 'Start map translation', 'マップの翻訳を始める', '开始翻译地图'],
  startCtaConnectAi: ['AI 연결하기', 'Connect an AI', 'AI を接続する', '连接 AI'],
  startCtaRestoreAll: ['모두 다시 포함하기', 'Include everything again', 'すべて戻す', '全部重新包含'],
  startCounting: ['다시 계산하는 중…', 'Recounting…', '再計算中…', '正在重新统计…'],
  startStarting: ['시작하는 중…', 'Starting…', '開始中…', '正在启动…'],
  factKept: ['이전 번역 {n}줄 그대로 유지', '{n} lines kept from before', '前の翻訳 {n} 行をそのまま維持', '保留已有译文 {n} 行'],
  factExisting: ['이미 번역됨 {n}줄', '{n} already translated', '翻訳済み {n} 行', '已有目标语 {n} 行'],
  factLeftOutModOne: ['1개 라이브러리 자동 제외 ({lines}줄)', '1 library mod skipped ({lines} lines)', 'ライブラリ 1 件を自動除外 ({lines} 行)', '自动跳过 1 个前置模组 ({lines} 行)'],
  factLeftOutMods: ['{mods}개 라이브러리 자동 제외 ({lines}줄)', '{mods} library mods skipped ({lines} lines)', 'ライブラリ {mods} 件を自動除外 ({lines} 行)', '自动跳过 {mods} 个前置模组 ({lines} 行)'],
  factLeftOutLines: ['제외한 {lines}줄', '{lines} lines left out', '除外 {lines} 行', '已排除 {lines} 行'],
  factUnreadable: ['읽지 못한 파일 {n}개 건너뜀', '{n} unreadable files skipped', '読めないファイル {n} 件をスキップ', '已跳过 {n} 个无法读取的文件'],
  factMapChunks: ['읽지 못한 청크 {n}개', '{n} unreadable chunks', '読めないチャンク {n} 件', '{n} 个无法读取的区块'],
  factMapProtected: ['명령어 보호 문구 {n}개 원문 유지', '{n} command strings kept as-is', 'コマンド保護の文言 {n} 件は原文維持', '保留 {n} 条命令相关原文'],
  factBehind: ['지금 진행 중인 {pack} 뒤에 바로 시작해요', 'Starts right after {pack} finishes', '進行中の {pack} のあとにすぐ始めます', '将在 {pack} 完成后立即开始'],
  capLinePaid: ['최대 US{cap} · {payer} 사용량별 과금', 'Up to US{cap} · pay per use via {payer}', '最大 US{cap} · {payer} 従量課金', '上限 US{cap} · 通过 {payer} 按量计费'],
  capLineOrg: ['최대 US{cap} · {org} 조직 계정 과금', 'Up to US{cap} · billed to {org}', '最大 US{cap} · {org} 組織アカウント課金', '上限 US{cap} · 由 {org} 组织账户计费'],
  capLineUnpriced: ['단가 정보가 없어 금액 상한을 정할 수 없어요 ({model})', 'Price unknown for {model} · no spending cap applies', '{model} の単価不明 · 上限を設定できません', '{model} 单价未知 · 无法设定费用上限'],
  capLinePlan: ['추가 비용 없음 · 구독 한도 사용', 'No extra cost · uses plan limit', '追加費用なし · プラン枠を使用', '无额外费用 · 使用订阅额度'],
  capLineFree: ['무료 · 내 컴퓨터에서 실행', 'Free · runs on this computer', '無料 · このコンピューターで実行', '免费 · 在本机运行'],
  presetQuick: ['빠르게', 'Quick', 'すばやく', '快速'],
  presetQuickDesc: ['빠른 AI로 번역하고 문제 있는 줄만 검수해요', 'Fast pass with review on flagged lines', '速い AI で翻訳し、問題のある行だけ確認', '快速翻译，仅审校有问题行'],
  presetBalanced: ['균형', 'Balanced', 'バランス', '均衡'],
  presetBalancedDesc: ['용어를 먼저 맞추고 모든 줄을 꼼꼼히 검수해요', 'Settles terms first and reviews every line', '用語を先にそろえて全行を確認', '先统一术语，再逐行审校'],
  presetBest: ['최고 품질', 'Best quality', '最高品質', '最佳质量'],
  presetBestDesc: ['가장 뛰어난 AI가 처음부터 끝까지 맡아요', 'Strongest AI from translation through review', '最も優れた AI が最初から最後まで担当', '全程使用最强 AI 翻译与审校'],
  recommendedTag: ['추천', 'Recommended', 'おすすめ', '推荐'],
  pricePlanShare: ['추가 비용 없음', 'No extra cost', '追加費用なし', '无额外费用'],
  planShareDetail: ['한도 약 {low}~{high}%', '~{low}–{high}% of limit', '枠の約 {low}～{high}%', '约占额度 {low}-{high}%'],
  priceFree: ['무료', 'Free', '無料', '免费'],
  priceUnknown: ['단가 미확인', 'Price unknown', '単価不明', '单价未知'],
  timeUnknown: ['시간 미확인', 'Time varies', '時間は変動', '耗时不定'],
  slowToggle: ['느긋하게 · 약 반값', 'Slow mode · about half price', 'ゆっくり · 約半額', '慢速模式 · 约半价'],
  slowMeta: ['{price} · {time}', '{price} · {time}', '{price} · {time}', '{price} · {time}'],
  switchApply: ['끝나면 게임에 바로 넣기', 'Put into the game when done', '終わったらすぐゲームに入れる', '完成后直接应用到游戏'],
  switchApplyMapLabel: ['번역된 맵 사본으로 저장', 'Save translated map copy', '翻訳済みマップのコピーを作成', '另存为已翻译地图副本'],
  switchApplyMeta: ['리소스팩과 언어 설정을 자동으로 맞춰요', 'Enables the resource pack and language automatically', 'リソースパックと言語設定を自動で合わせます', '自动启用资源包并设置语言'],
  switchApplyMapMeta: ['원본 맵은 두고 번역된 사본으로 저장해요', 'Keeps the original and saves a translated copy', '元のマップは残し、翻訳済みコピーを作ります', '保留原地图，另存为已翻译副本'],
  switchShare: ['moru.gg에 함께 나누기', 'Share on moru.gg', 'moru.gg でみんなと共有', '分享到 moru.gg'],
  switchShareMeta: ['다른 사람도 이 번역을 바로 받을 수 있어요', 'So others can grab this translation in one click', 'ほかの人もこの翻訳をすぐ受け取れます', '让其他人也能一键获取此翻译'],
  detailsBtn: ['자세히', 'Details', 'くわしく', '详细设置'],
  detailSheetTitle: ['번역 자세히 설정', 'Translation details', '翻訳のくわしい設定', '详细翻译设置'],
  detailCostSection: ['예상 비용 · 상한', 'Estimated cost & cap', '予想費用・上限', '预估费用与上限'],
  detailCostBoth: ['{about} · US{usd}', '{about} · US{usd}', '{about} · US{usd}', '{about} · US{usd}'],
  detailCapExact: ['최대 상한 US{cap}', 'Cap US{cap}', '上限 US{cap}', '上限 US{cap}'],
  detailLangSection: ['언어 · 말투', 'Language & tone', '言語・文体', '语言与风格'],
  detailScopeSection: ['번역할 범위', 'What to translate', '翻訳する範囲', '翻译范围'],
  detailAiSection: ['담당 AI 구성', 'Assigned AIs', '担当 AI の構成', 'AI 分配方案'],
  detailLoadingOffers: ['비용과 시간을 계산하고 있어요', 'Calculating estimate and time', '費用と時間を計算しています', '正在估算费用和耗时'],
  detailFooterLines: ['번역할 {lines}줄', '{lines} lines to translate', '翻訳対象 {lines} 行', '共 {lines} 行待翻译'],

  // Step 4 — Working
  workStartingTitle: ['번역을 준비하고 있어요', 'Getting everything ready', '翻訳の準備をしています', '正在准备翻译'],
  workWorkingTitle: ['번역하고 있어요', 'Translating now', '翻訳しています', '正在翻译'],
  workReviewingTitle: ['번역을 검수하고 있어요', 'Reviewing the translation', '翻訳を確認しています', '正在审校译文'],
  workFinishingTitle: ['마무리하고 있어요', 'Finishing up', '仕上げています', '正在收尾'],
  workQueuedTitle: ['순서를 기다리고 있어요', 'Waiting in line', '順番を待っています', '正在排队等待'],
  workPausedTitle: ['잠시 멈춰 두었어요', 'Paused for now', '一時停止しています', '已暂停'],
  workStoppedTitle: ['그만둔 번역이에요', 'You stopped this translation', '中止した翻訳です', '已停止的翻译'],
  workPausedLimitTitle: ['한도에 닿아 멈춰 있어요', 'Paused at the usage limit', '利用上限のため一時停止中', '达到限额已暂停'],
  workWaitLimitTitle: ['잠시 쉬고 이어서 할게요', 'Waiting for the limit to lift', '上限の解除を待っています', '正在等待限额恢复'],
  workWaitNetworkTitle: ['인터넷 연결을 기다리고 있어요', 'Waiting for the network', 'ネットワークを待っています', '正在等待网络连接'],
  workWaitRetryTitle: ['잠시 뒤 다시 시도할게요', 'Trying again shortly', 'まもなく再試行します', '稍后自动重试'],
  reassureBackground: ['창을 닫아도 혼자서 끝까지 해요', 'Keeps working even if you close this window', 'ウィンドウを閉じても最後まで続けます', '关闭窗口也会在后台继续完成'],
  reassureKeepOpen: ['끝날 때까지 창을 열어 두세요 · 최소화해도 돼요', 'Keep this window open until done · minimizing is fine', '終わるまでウィンドウを開いたままにしてください · 最小化は大丈夫です', '完成前请保持窗口打开 · 可以最小化'],
  timeLeft: ['{time} 남음', '{time} left', '残り {time}', '剩余 {time}'],
  linesCount: ['{done} / {total}줄', '{done} / {total} lines', '{done} / {total} 行', '{done} / {total} 行'],
  speedPerMin: ['분당 {n}줄', '{n} lines/min', '{n} 行/分', '每分钟 {n} 行'],
  slowedBanner: ['속도 제한에 맞춰 천천히 진행 중 · 동시 {n}개', 'Slowed for rate limit · {n} at once', '速度制限に合わせて減速中 · 同時 {n}', '已按限速放缓 · 同时 {n} 路'],
  waitUntilExact: ['{time} 뒤에 자동으로 이어서 해요', 'Continues automatically in {time}', '{time} 後に自動で再開します', '{time} 后自动继续'],
  waitUntilUnsure: ['약 {time} 뒤에 다시 확인해 볼게요', 'Will check again in about {time}', '約 {time} 後に再確認します', '约 {time} 后重新检查'],
  waitGoesOnToggle: ['한도가 풀리면 자동으로 이어서 하기', 'Continue automatically when ready', '準備ができたら自動で再開', '恢复后自动继续'],
  ctaContinueOtherAi: ['{name} 지금 이어서', 'Continue now with {name}', '{name} で今すぐ続ける', '立即改用 {name} 继续'],
  ctaContinueWithThis: ['이 AI로 이어서', 'Continue with it', 'この AI で続ける', '用它继续'],
  ctaCheckNow: ['지금 다시 확인', 'Check again now', '今すぐ再確認', '立即重试'],
  ctaResume: ['이어서 번역', 'Resume translation', '翻訳を再開', '继续翻译'],
  ctaPause: ['잠시 멈추기', 'Pause', '一時停止', '暂停'],
  ctaPausing: ['멈추는 중…', 'Pausing…', '一時停止中…', '正在暂停…'],
  ctaCancelling: ['그만두는 중…', 'Stopping…', '中止中…', '正在停止…'],
  ctaStop: ['그만두기', 'Stop', 'やめる', '停止'],
  ctaInspect: ['자세히', 'Inspect', 'くわしく', '查看详情'],
  crewActive: ['번역 {n}', 'Translating {n}', '翻訳 {n}', '翻译 {n}'],
  crewReview: ['검수 {n}', 'Reviewing {n}', '確認 {n}', '审校 {n}'],
  crewTerms: ['용어 {n}', 'Terms {n}', '用語 {n}', '术语 {n}'],
  crewRedo: ['재번역 {n}', 'Redoing {n}', '再翻訳 {n}', '重译 {n}'],
  tabLiveLines: ['실시간 줄', 'Live lines', 'リアルタイム', '实时译文'],
  tabLiveFixes: ['고친 표현', 'Fixes', '直した表現', '已修正'],
  liveEmpty: ['첫 번역 줄이 곧 여기에 나타나요', 'Translated lines will appear here shortly', '最初の訳文がまもなくここに表示されます', '首批译文即将显示在这里'],
  liveFixesEmpty: ['검수에서 고친 표현이 여기에 나타나요', 'Reviewer corrections will appear here', '校正で直した表現がここに表示されます', '审校修正的内容将显示在这里'],
  otherAisTitle: ['다른 AI로 바로 이어서 할 수 있어요', 'Continue right away with another AI', '別の AI ですぐ続けられます', '可立即切换其他 AI 继续'],
  spentSoFar: ['지금까지 {about} (US{usd})', '{about} spent so far (US{usd})', 'ここまで {about} (US{usd})', '目前已用 {about} (US{usd})'],
  switchedNotice: ['응답 문제로 {model} 이어서 진행 중이에요', 'Switched to {model} automatically', '応答の問題により {model} に切り替えて続行中', '因响应异常已自动切换为 {model}'],

  // Stage names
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

  // Needs-you headlines & CTAs
  need_sign_in_title: ['AI 로그인이 만료됐어요', 'Your AI sign-in expired', 'AI のログインが切れました', 'AI 登录已过期'],
  need_sign_in_sub: ['다시 로그인하면 멈춘 곳부터 이어서 해요', 'Sign in again to pick up right where it stopped', 'もう一度ログインすると続きから再開します', '重新登录后即可从断点继续'],
  need_credit_title: ['AI 크레딧이 부족해요', 'Out of AI credit', 'AI のクレジットが不足しています', 'AI 余额不足'],
  need_credit_sub: ['충전하거나 다른 AI로 바로 이어서 할 수 있어요', 'Top up your account or switch to another AI', 'チャージするか別の AI で続けられます', '充值或切换其他 AI 即可继续'],
  need_approval_title: ['남은 번역을 계속할까요?', 'Approve the remaining cost?', '残りの翻訳を続けますか？', '确认剩余翻译费用？'],
  need_approval_sub: ['남은 {lines}줄을 마치려면 확인이 필요해요', 'Confirm the estimate to finish the remaining {lines} lines', '残り {lines} 行を終えるには確認が必要です', '确认费用后继续完成剩余 {lines} 行'],
  need_budget_title: ['정해 둔 금액 상한에 닿았어요', 'Reached your spending limit', '設定した上限金額に達しました', '已达到设定的预算上限'],
  need_budget_sub: ['남은 {lines}줄을 이어서 번역할까요?', 'Continue translating the remaining {lines} lines?', '残り {lines} 行を続けて翻訳しますか？', '要继续翻译剩余的 {lines} 行吗？'],
  need_folder_title: ['모드팩 폴더를 찾지 못했어요', 'Could not find the modpack folder', 'Modpack フォルダーが見つかりません', '找不到整合包文件夹'],
  need_folder_sub: ['폴더가 옮겨졌거나 이름이 바뀌었어요', 'The folder may have been moved or renamed', 'フォルダーが移動または名前変更されたようです', '文件夹可能已被移动或重命名'],
  need_disk_title: ['저장 공간이 부족해요', 'Not enough disk space', 'ディスクの空き容量が足りません', '磁盘空间不足'],
  need_disk_sub: ['공간을 조금 비운 뒤 이어서 번역해 주세요', 'Free a little space, then resume', '空き容量を確保してから再開してください', '清理部分空间后即可继续'],
  need_version_title: ['모드팩 버전이 바뀌었어요', 'The modpack was updated', 'Modpack のバージョンが変わりました', '整合包版本已发生变化'],
  need_version_sub: ['바뀐 파일을 다시 확인한 뒤 이어서 할게요', 'We will re-check the updated files and keep what is done', '変わったファイルを確認し直してから続けます', '重新检查变动文件后保留已完成译文'],
  need_model_title: ['쓰던 AI를 찾을 수 없어요', 'That AI is no longer available', '使っていた AI が見つかりません', '原先使用的 AI 已不可用'],
  need_model_sub: ['다른 AI를 고르면 멈춘 곳부터 이어서 해요', 'Pick another AI to continue where it left off', '別の AI を選ぶと続きから再開します', '选择其他 AI 即可从断点继续'],
  need_nothing_title: ['더 번역할 줄이 없어요', 'Nothing left to translate', 'これ以上翻訳する行がありません', '已没有需要翻译的内容'],
  need_nothing_sub: ['다른 모드팩을 골라 번역할 수 있어요', 'You can pick another modpack', 'ほかの Modpack を選べます', '可以选择其他整合包'],
  need_batch_title: ['배치 요청이 거절됐어요', 'The batch request was refused', 'バッチリクエストが拒否されました', '批量请求被拒绝'],
  need_batch_sub: ['일반 방식으로 바로 이어서 번역할 수 있어요', 'Resume directly in standard mode', '通常モードですぐ再開できます', '可直接以常规模式继续翻译'],
  need_trouble_title: ['오류가 반복돼 잠시 멈췄어요', 'Paused after repeated errors', 'エラーが続いたため一時停止しました', '因连续出错已暂停'],
  need_trouble_sub: ['지금까지 번역한 내용은 안전하게 저장돼 있어요', 'Everything translated so far is safely saved', 'ここまでの翻訳は安全に保存されています', '目前完成的译文已安全保存'],
  fix_see_price: ['확인하고 이어서 번역', 'Confirm and continue', '確認して続ける', '确认并继续'],
  fix_sign_in: ['다시 로그인하기', 'Sign in again', 'もう一度ログイン', '重新登录'],
  fix_top_up: ['충전 페이지 열기', 'Open top-up page', 'チャージページを開く', '打开充值页面'],
  fix_choose_ai: ['다른 AI 고르기', 'Choose another AI', '別の AI を選ぶ', '选择其他 AI'],
  fix_find_folder: ['폴더 다시 찾기', 'Locate folder', 'フォルダーを探す', '重新定位文件夹'],
  fix_check_again: ['다시 확인하기', 'Check pack again', 'もう一度確認', '重新检查'],
  fix_resume: ['이어서 번역', 'Resume translation', '翻訳を再開', '继续翻译'],
  fix_other_pack: ['다른 모드팩 고르기', 'Choose another pack', '別の Modpack を選ぶ', '选择其他整合包'],

  // Step 5 — Done
  doneTitle: ['번역이 끝났어요', 'Translation complete', '翻訳が終わりました', '翻译已完成'],
  doneMapTitle: ['맵 번역이 끝났어요', 'Map translation complete', 'マップの翻訳が終わりました', '地图翻译已完成'],
  doneRunningTitle: ['게임이 닫히면 바로 넣을게요', 'Waiting for the game to close', 'ゲームが閉じたらすぐ入れます', '等待游戏关闭后自动应用'],
  doneUnsureTitle: ['게임이 꺼져 있는지 확인해 주세요', 'Check if Minecraft is closed', 'ゲームが閉じているか確認してください', '请确认游戏是否已关闭'],
  donePartialTitle: ['{n}줄이 원문으로 남았어요', '{n} lines stayed in the source language', '{n} 行が原文のまま残りました', '有 {n} 行保留了原文'],
  doneV20Title: ['moru 2.0에서 번역한 모드팩이에요', 'Translated with moru 2.0', 'moru 2.0 で翻訳した Modpack です', '这是用 moru 2.0 翻译的整合包'],
  doneFailedPlaceTitle: ['번역은 끝났지만 게임에 넣지 못했어요', 'Translated, but could not apply to the game', '翻訳は完了しましたがゲームに入れられませんでした', '翻译已完成，但未能应用到游戏'],
  doneTakenOutTitle: ['게임에서 번역을 빼 두었어요', 'Removed from the game', 'ゲームから翻訳を外しました', '已从游戏中移除译文'],
  ctaLaunchGame: ['게임 켜기', 'Launch game', 'ゲームを起動', '启动游戏'],
  ctaOpenLauncher: ['{launcher} 열기', 'Open {launcher}', '{launcher} を開く', '打开 {launcher}'],
  ctaOtherPack: ['다른 모드팩 번역하기', 'Translate another pack', '別の Modpack を翻訳', '翻译其他整合包'],
  ctaOpenMapFolder: ['맵 폴더 열기', 'Open map folder', 'マップフォルダーを開く', '打开地图文件夹'],
  ctaSaveZip: ['ZIP으로 저장', 'Save as ZIP', 'ZIP で保存', '保存为 ZIP'],
  ctaApplyGameNow: ['게임에 지금 넣기', 'Apply to game now', '今すぐゲームに入れる', '立即应用到游戏'],
  ctaGameIsClosed: ['게임 껐어요 · 지금 넣기', 'Game is closed · apply now', 'ゲームを閉じた · 今すぐ入れる', '已关闭游戏 · 立即应用'],
  ctaRetryLeft: ['원문 {n}줄 다시 번역', 'Retry {n} source lines', '原文の {n} 行を再翻訳', '重译 {n} 行原文'],
  ctaReviewAll: ['전체 한 번에 검수하기', 'Review entire pack', '全体をまとめて校正', '一键全文审校'],
  ctaOpenReview: ['검수하기', 'Review lines', '校正する', '审校译文'],
  ctaManualExport: ['파일 직접 내보내기', 'Export files', 'ファイルを書き出す', '手动导出文件'],
  ctaTakeOut: ['게임에서 빼기', 'Remove from game', 'ゲームから外す', '从游戏中移除'],
  ctaOpenFolder: ['폴더 열기', 'Open folder', 'フォルダーを開く', '打开文件夹'],
  placeAppliedFact: ['게임에 바로 들어갔어요 · 리소스팩 {pack}', 'Applied to game · resource pack {pack}', 'ゲームに入りました · リソースパック {pack}', '已应用到游戏 · 资源包 {pack}'],
  placeAppliedPlain: ['게임에 바로 들어갔어요', 'Applied to game', 'ゲームに入りました', '已应用到游戏'],
  placeRestartNote: ['게임이 켜진 채로 넣었어요 · 마인크래프트를 다시 켜면 적용돼요', 'Applied while running · restart Minecraft to see it', '起動中に入れました · 再起動すると反映されます', '应用时游戏正在运行 · 重启 Minecraft 即可生效'],
  placeManualDatapack: ['데이터팩은 월드 폴더에 직접 넣어 주세요', 'Copy the datapack into your world folder manually', 'データパックはワールドフォルダーに手動で入れてください', '数据包请手动放入世界文件夹'],
  placeWaitGame: ['마인크래프트를 닫으면 자동으로 게임에 들어가요', 'It will apply automatically as soon as you close Minecraft', 'Minecraft を閉じると自動でゲームに入ります', '关闭 Minecraft 后会自动应用'],
  placeWaitUnsure: ['게임이 닫혀 있다면 아래 버튼으로 바로 넣을 수 있어요', 'If the game is already closed, apply it now below', '閉じていれば下のボタンですぐ入れられます', '如果游戏已关闭，可点击下方按钮立即应用'],
  mapCopySaved: ['번역된 사본 위치: {dir}', 'Translated copy saved at {dir}', '翻訳済みコピーの保存先: {dir}', '已翻译副本位置：{dir}'],
  statLines: ['번역한 줄', 'Translated lines', '翻訳した行', '已译行数'],
  statReviewed: ['검수한 줄', 'Reviewed lines', '校正した行', '已审校行数'],
  statCorrected: ['고친 표현', 'Refined expressions', '直した表現', '优化表达'],
  statTerms: ['통일된 용어', 'Unified terms', '統一した用語', '统一术语'],
  statLeft: ['원문 유지', 'Kept in source', '原文のまま', '保留原文'],
  v20ReviewCardTitle: ['한 번에 전체 검수할 수 있어요', 'Full-pack review is available', '全体をまとめて校正できます', '可进行整包全面审校'],
  v20ReviewCardSub: ['2.0에서 번역된 문장을 2.1 검수 기준으로 다듬고 용어를 맞춰요', 'Polish 2.0 lines and unify terminology with 2.1 review', '2.0 の訳文を 2.1 の基準で整えて用語をそろえます', '按 2.1 标准润色旧版译文并统一术语'],
  retryingProgress: ['원문 {done} / {total}줄 다시 번역하는 중…', 'Retrying {done} / {total} lines…', '原文 {done} / {total} 行を再翻訳中…', '正在重译 {done} / {total} 行…'],
  retryingFixed: ['{n}줄을 새로 번역했어요', '{n} lines translated', '{n} 行を新しく翻訳しました', '新翻译了 {n} 行'],
  shareDoneTitle: ['moru.gg에 나눴어요', 'Shared on moru.gg', 'moru.gg で共有しました', '已分享到 moru.gg'],
  shareOpenSite: ['moru.gg 열기', 'Open moru.gg', 'moru.gg を開く', '打开 moru.gg'],
  shareCopyLink: ['링크 복사', 'Copy link', 'リンクをコピー', '复制链接'],
  shareCopied: ['링크를 복사했어요', 'Link copied', 'リンクをコピーしました', '已复制链接'],
  shareWaitOffline: ['인터넷이 연결되면 자동으로 moru.gg에 올려요', 'Will share automatically once back online', 'ネットにつながると自動で moru.gg に共有します', '联网后会自动上传至 moru.gg'],
  shareRetryNow: ['지금 다시 시도', 'Try now', '今すぐ再試行', '立即重试'],
  shareOffTitle: ['moru.gg에 아직 올리지 않았어요', 'Not shared on moru.gg yet', 'まだ moru.gg に共有していません', '尚未分享到 moru.gg'],
  shareNow: ['지금 나누기', 'Share now', '今すぐ共有', '立即分享'],
  shareUnnamedTitle: ['모드팩 이름을 알려 주시면 나눌 수 있어요', 'Name this modpack to share it', 'Modpack 名を入力すると共有できます', '填写整合包名称即可分享'],
  shareUnnamedPlaceholder: ['예: Hollow Era II', 'e.g. Hollow Era II', '例: Hollow Era II', '例如：Hollow Era II'],
  shareWithName: ['이 이름으로 나누기', 'Save name & share', 'この名前で共有', '以此名称分享'],
  shareFailedTitle: ['moru.gg에 올리지 못했어요', 'Could not share on moru.gg', 'moru.gg に共有できませんでした', '未能分享到 moru.gg'],
  spentFinal: ['총 {about} 사용 (US{usd})', 'Spent {about} (US{usd})', '合計 {about} 使用 (US{usd})', '共花费 {about} (US{usd})'],
  spentPlan: ['추가 비용 없음 · 구독 한도 사용', 'No extra cost · plan limit used', '追加費用なし · プラン枠を使用', '无额外费用 · 使用订阅额度'],
  spentFree: ['무료 · 내 컴퓨터에서 번역', 'Free · translated locally', '無料 · ローカル翻訳', '免费 · 本机翻译'],

  // Chat drawer
  chatTitle: ['말로 시키기', 'Ask moru', '言葉で頼む', '对话操作'],
  chatPlaceholder: ['예: All the Sky 번역해 줘', 'e.g. Translate All the Sky', '例: All the Sky を翻訳して', '例如：帮我翻译 All the Sky'],
  chatEmptyHint: ['모드팩 이름을 말하면 바로 번역하거나 상태를 알려 드려요', 'Name a modpack to start translating or check on a job', 'Modpack 名を伝えるとすぐ翻訳や状態の確認ができます', '说出整合包名称即可直接开始翻译或查看进度'],
  chatOpenScreen: ['화면 열기', 'Open screen', '画面を開く', '打开界面'],
  chatStartWithPrice: ['{price} (최대 US{cap}) · 번역 시작', '{price} (cap US{cap}) · Start', '{price} (上限 US{cap}) · 翻訳開始', '{price} (上限 US{cap}) · 开始翻译'],
  chatStartUnpriced: ['단가 미확인 · 번역 시작', 'Price unknown · Start', '単価不明 · 翻訳開始', '单价未知 · 开始翻译'],
  chatRefusedRunning: ['이미 다른 번역이 진행 중이에요', 'Another translation is already running', 'すでに別の翻訳が進行中です', '已有其他翻译正在进行中'],
  chatRefusedOne: ['한 메시지에서는 번역 하나만 시작할 수 있어요', 'Only one translation can start per message', '1 回のメッセージで開始できる翻訳は 1 つだけです', '每条消息只能启动一个翻译任务'],
  chatRefusedOther: ['다른 모드팩을 가리키는 요청이라 시작하지 않았어요', 'Stopped because it refers to a different modpack', '別の Modpack を指しているため開始しませんでした', '由于指向其他整合包，未启动翻译'],
  chatOpenActive: ['진행 중인 작업 열기', 'Open active job', '進行中の作業を開く', '打开当前任务'],
  chatCancelled: ['취소됐어요', 'Cancelled', 'キャンセルしました', '已取消'],

  // Past work drawer & Delete modal
  historyEmpty: ['아직 번역한 작업이 없어요', 'No past jobs yet', 'まだ翻訳した作業はありません', '还没有历史任务'],
  historySearch: ['작업 이름 검색', 'Find past work', '作業を検索', '搜索历史任务'],
  deleteModalTitle: ['이 작업을 지울까요?', 'Delete this job?', 'この作業を削除しますか？', '要删除这个任务吗？'],
  deleteModalKeep: ['게임에 이미 넣은 번역 파일과 번역 메모리는 지워지지 않아요', 'Translations already applied to your game and your translation memory stay safe', 'ゲームに適用済みの翻訳と翻訳メモリはそのまま残ります', '已应用到游戏的译文文件和翻译记忆库不会被删除'],
  deleteModalDrop: ['작업 기록, 검수 이력, 임시 캐시만 삭제돼요', 'Only the job history, review log, and temporary cache are removed', '作業記録・校正履歴・一時キャッシュのみ削除されます', '仅会删除任务记录、审校历史和临时缓存'],
  deleteConfirmBtn: ['작업 삭제', 'Delete job', '作業を削除', '删除任务'],
  deleteBlockedRunning: ['진행 중인 작업은 먼저 멈춰야 지울 수 있어요', 'Stop the running job before deleting it', '進行中の作業は止めてから削除してください', '请先停止运行中的任务再删除'],
  deleteBlockedApplied: ['게임에 적용 중인 작업은 먼저 게임에서 뺀 뒤 지울 수 있어요', 'Remove from the game first before deleting', '先にゲームから外してから削除してください', '请先从游戏中移除译文再删除'],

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
  setAbout: ['정보', 'About', 'このアプリについて', '关于'],
  setOpenToolbox: ['도구 모음 열기', 'Open toolbox', 'ツールボックスを開く', '打开工具箱'],
  setOpenPictures: ['이미지 글자 번역', 'Picture text review', '画像の文字を翻訳', '图片文字审校'],

  // Review desk additions
  revTabLines: ['번역 줄', 'Lines', '翻訳行', '译文行'],
  revTabMap: ['맵 장면', 'Map scenes', 'マップ場面', '地图场景'],
  revTabPictures: ['이미지 글자', 'Picture text', '画像の文字', '图片文字'],
  revSideTerms: ['용어', 'Terms', '用語', '术语'],
  revSideFixes: ['교정', 'Fixes', '校正提案', '审校建议'],
  revSideHistory: ['기록', 'History', '履歴', '历史'],
  revAllMods: ['모든 파일 · 모드', 'All files & mods', 'すべてのファイル', '所有文件与模组'],
  revAllKinds: ['모든 종류', 'All kinds', 'すべての種類', '所有类型'],
  revWithheld: ['원문 유지', 'Kept source', '原文維持', '保留原文'],
  revPrevLine: ['이전 줄', 'Prev', '前の行', '上一行'],
  revNextLine: ['다음 줄', 'Next', '次の行', '下一行'],
  revKeyboardHint: ['↑↓ 이동 · Enter 편집 · Ctrl+Z 되돌리기', '↑↓ move · Enter edit · Ctrl+Z undo', '↑↓ 移動 · Enter 編集 · Ctrl+Z 元に戻す', '↑↓ 移动 · Enter 编辑 · Ctrl+Z 撤销'],
  revMatchedTerms: ['이 줄에 나온 용어', 'Terms in this line', 'この行の用語', '此行涉及的术语'],
  revNoMatchedTerms: ['이 줄과 겹치는 용어가 없어요', 'No terms match this line', 'この行に一致する用語はありません', '此行没有匹配的术语'],
  revMapContext: ['주변 문맥', 'Surrounding lines', '前後の文脈', '上下文'],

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

export function fmt(template: string, vars: Record<string, string | number>): string {
  let out = template;
  for (const [k, v] of Object.entries(vars)) out = out.replaceAll(`{${k}}`, String(v));
  return out;
}

/** Attach natural Korean 로/으로 particle; other locales return the name unchanged. */
export function withInstrument(name: string, locale: Locale): string {
  if (locale !== 'ko' || !name) return name;
  const last = name.trim().at(-1) ?? '';
  const code = last.charCodeAt(0);
  if (code >= 0xac00 && code <= 0xd7a3) {
    const jong = (code - 0xac00) % 28;
    return jong === 0 || jong === 8 ? `${name}로` : `${name}으로`;
  }
  return /[mnlkpbt]$/i.test(last) && !/e$/i.test(last) ? `${name}으로` : `${name}로`;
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

export function packStateLabel(state: PackState, applied: boolean, newLines: number | null, locale: Locale, t: FlowCopy): string {
  if (state === 'shared') return t.stateShared;
  if (state === 'updated') {
    return newLines ? fmt(t.stateUpdated, { n: new Intl.NumberFormat(locale).format(newLines) }) : t.stateUpdatedPlain;
  }
  if (state === 'translated') return applied ? t.stateApplied : t.stateTranslated;
  return t.stateNew;
}

export function needCopy(need: JobNeed, t: FlowCopy): { title: string; sub: string } {
  return { title: t[`need_${need}_title`], sub: t[`need_${need}_sub`] };
}

export function fixLabel(fix: 'see_price' | 'sign_in' | 'top_up' | 'choose_ai' | 'find_folder' | 'check_again' | 'resume' | 'other_pack', t: FlowCopy): string {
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
  };
  return map[kind];
}

export function followUpHoldNote(hold: FollowUp['hold'], t: FlowCopy): string | null {
  if (hold === 'game') return t.placeWaitGame;
  if (hold === 'game_unsure') return t.placeWaitUnsure;
  if (hold === 'network' || hold === 'site') return t.shareWaitOffline;
  if (hold === 'name') return t.shareUnnamedTitle;
  if (hold === 'folder') return t.prob_folder_gone;
  return null;
}

export function aiDisplayName(provider: string, t: FlowCopy, fallbackName: (id: string) => string): string {
  if (provider === 'claude-code') return t.claudeCodeName;
  if (provider === 'openai-codex') return t.codexName;
  return fallbackName(provider);
}
