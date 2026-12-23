import { mapCauses } from './mapCopy';

// More of the flow's words, in the order of the languages: ko, en, ja, zh-CN.

type Entry = readonly [string, string, string, string];

/** What went wrong, by the code the app gives it (`code: raw text`), and what puts it right. `{file}` is the raw text. */
export const problemWords = {
  prob_price_unseen: ['예상 비용을 먼저 보여 드릴게요. 확인하고 다시 눌러 주세요.', 'Here is the estimate first. Check it and press again.', '先に見積もりを表示します。確認してもう一度押してください。', '先显示预估费用。确认后请再次点击。'],
  prob_limit_unpriced: ['이 AI는 단가를 알 수 없어 정해 둔 금액 상한을 지킬 수 없어요. 상한을 끄거나 다른 AI를 골라 주세요.', 'This AI has no known price, so your spending limit cannot hold. Turn the limit off or choose another AI.', 'この AI は単価が不明なため、設定した上限を守れません。上限をオフにするか別の AI を選んでください。', '此 AI 的单价未知，无法保证您设定的上限。请关闭上限或选择其他 AI。'],
  prob_no_ai: ['번역할 AI가 아직 없어요. AI를 먼저 연결해 주세요.', 'No AI is connected yet. Connect one first.', '翻訳する AI がまだありません。先に接続してください。', '尚未连接用于翻译的 AI。请先连接。'],
  prob_ai_unknown: ['이 AI에서 번역에 쓸 모델을 찾지 못했어요. 다른 AI를 골라 주세요.', 'This AI lists no model that can translate. Choose another one.', 'この AI には翻訳に使えるモデルがありません。別の AI を選んでください。', '此 AI 没有可用于翻译的模型。请选择其他 AI。'],
  prob_batches_out: ['이미 보낸 묶음을 제공사가 아직 처리하고 있어요. 끝나면 다른 AI로 이어서 할 수 있어요.', 'The provider is still working on batches it was sent. Another AI can go on once they end.', '送信済みのバッチを提供元がまだ処理中です。終わると別の AI で続けられます。', '提供商仍在处理已发送的批次。处理完成后可改用其他 AI。'],
  prob_version_changed: ['모드팩이 다른 버전으로 바뀌었어요. 새로 번역을 시작해 주세요.', 'The modpack is another version now. Start a new translation for it.', 'Modpack が別のバージョンになりました。新しく翻訳を始めてください。', '整合包已是另一个版本。请重新开始翻译。'],
  prob_nothing: ['번역할 글이 없어요. 다른 모드팩이나 맵을 골라 주세요.', 'There is nothing to translate. Choose another modpack or map.', '翻訳する文がありません。別の Modpack かマップを選んでください。', '没有可翻译的文本。请选择其他整合包或地图。'],
  prob_scan_cancelled: ['확인을 멈췄어요.', 'The check was stopped.', '確認を中止しました。', '已停止检查。'],
  prob_taken: ['moru.gg에서 받은 번역이라 여기서 고치거나 나눌 수 없어요. 직접 번역하면 바꿀 수 있어요.', 'This translation came from moru.gg, so it cannot be changed or shared here. Translate it yourself to change it.', 'moru.gg から受け取った翻訳のため、ここでは変更も共有もできません。自分で翻訳すると変更できます。', '此译文来自 moru.gg，无法在此修改或分享。自行翻译后即可修改。'],
  prob_taken_gone: ['moru.gg에 지금은 이 번역이 없어요. 직접 번역할 수 있어요.', 'moru.gg does not have this translation any more. You can translate it yourself.', 'この翻訳は moru.gg にもうありません。自分で翻訳できます。', 'moru.gg 上已没有此译文。可以自行翻译。'],
  prob_taken_broken: ['moru.gg의 번역 파일이 손상돼 받지 못했어요. 직접 번역할 수 있어요.', 'The translation on moru.gg is damaged. You can translate it yourself.', 'moru.gg の翻訳ファイルが壊れているため受け取れませんでした。自分で翻訳できます。', 'moru.gg 上的译文文件已损坏，无法获取。可以自行翻译。'],
  prob_patch_newer: ['더 새로운 moru로 만든 번역이에요. moru를 업데이트해 주세요.', 'A newer moru made this translation. Update moru to use it.', '新しい moru で作られた翻訳です。moru を更新してください。', '此译文由更新版本的 moru 制作。请更新 moru。'],
  prob_patch_mismatch: ['이 맵에 맞는 줄이 없는 번역이에요. 다른 맵의 번역이에요.', 'Nothing of this translation fits this map. It was made for another one.', 'このマップに合う行がない翻訳です。別のマップ用です。', '此译文与该地图不匹配，是为其他地图制作的。'],
  prob_other_pack: ['고른 폴더가 이 번역의 모드팩이 아니에요. 원래 모드팩의 폴더를 골라 주세요.', 'That folder is another modpack. Choose the folder of the one this translation is for.', '選んだフォルダーは別の Modpack です。この翻訳の Modpack を選んでください。', '所选文件夹是另一个整合包。请选择此翻译对应的整合包文件夹。'],
  prob_launcher_missing: ['런처를 찾지 못했어요. 런처를 직접 켜 주세요.', 'The launcher was not found. Open it yourself.', 'ランチャーが見つかりません。ご自身で起動してください。', '未找到启动器。请手动打开。'],
  prob_game_running: ['마인크래프트가 켜져 있어요. 게임을 끄고 다시 눌러 주세요.', 'Minecraft is running. Close it and press again.', 'Minecraft が起動中です。終了してからもう一度押してください。', 'Minecraft 正在运行。请关闭后再次点击。'],
  prob_game_unsure: ['마인크래프트가 꺼져 있는지 알 수 없어요. 꺼져 있으면 다시 눌러 주세요.', 'It is not clear whether Minecraft is closed. Press again if it is.', 'Minecraft が終了しているか確認できません。終了していればもう一度押してください。', '无法确认 Minecraft 是否已关闭。如已关闭请再次点击。'],
  prob_world: mapCauses['world-invalid'],
  prob_world_several: mapCauses['world-several'],
  prob_world_open: mapCauses['world-open'],
  prob_world_old: mapCauses['world-old'],
  prob_world_bedrock: mapCauses['world-bedrock'],
  prob_world_large: mapCauses['world-large'],
  prob_world_limit: mapCauses['world-limit'],
  prob_world_changed: mapCauses['world-changed'],
  prob_world_destination: mapCauses['world-destination'],
  prob_signin: ['AI 로그인을 확인하지 못했어요. 다시 로그인해 주세요.', 'The AI sign-in could not be used. Sign in again.', 'AI のログインを確認できませんでした。もう一度ログインしてください。', '无法使用 AI 登录。请重新登录。'],
  prob_refused_program: ['{file} 때문에 moru.gg가 받지 않았어요. 프로그램이나 모드는 올릴 수 없어요.', 'moru.gg did not take it because of {file}. Programs and mods cannot be uploaded.', '{file} が含まれるため moru.gg に受け付けられませんでした。プログラムと Mod はアップロードできません。', '由于包含 {file}，moru.gg 未接受。不能上传程序和模组。'],
  prob_refused_path: ['{file} 파일이 압축 밖의 폴더를 가리켜 moru.gg가 받지 않았어요.', 'moru.gg did not take it: {file} would unpack outside its folder.', '{file} がフォルダーの外に展開されるため、moru.gg に受け付けられませんでした。', '{file} 会解压到文件夹之外，moru.gg 未接受。'],
  prob_refused_encrypted: ['{file} 파일이 암호로 잠겨 있어 moru.gg가 받지 않았어요.', 'moru.gg did not take it: {file} is encrypted.', '{file} が暗号化されているため、moru.gg に受け付けられませんでした。', '{file} 已加密，moru.gg 未接受。'],
  prob_refused_size: ['{file} 용량이 너무 커서 moru.gg가 받지 않았어요.', 'moru.gg did not take it: {file} is too large.', '{file} が大きすぎるため、moru.gg に受け付けられませんでした。', '{file} 过大，moru.gg 未接受。'],
  prob_refused_format: ['{file} 파일을 moru.gg가 읽지 못했어요. 다시 나눠 주세요.', 'moru.gg could not read {file}. Share it again.', '{file} を moru.gg が読み込めませんでした。もう一度共有してください。', 'moru.gg 无法读取 {file}。请重新分享。'],
} satisfies Record<string, Entry>;

export const problemKeys: Record<string, keyof typeof problemWords> = {
  'price-unseen': 'prob_price_unseen', 'approval-needed': 'prob_price_unseen', 'limit-unpriced': 'prob_limit_unpriced',
  'ai-missing': 'prob_no_ai', 'key-missing': 'prob_no_ai', 'ai-unknown': 'prob_ai_unknown', 'model-unknown': 'prob_ai_unknown',
  'batches-out': 'prob_batches_out', 'version-changed': 'prob_version_changed', 'nothing-to-translate': 'prob_nothing',
  'scan-cancelled': 'prob_scan_cancelled', taken: 'prob_taken', 'taken-gone': 'prob_taken_gone', 'taken-broken': 'prob_taken_broken',
  'patch-invalid': 'prob_taken_broken', 'patch-large': 'prob_taken_broken', 'patch-empty': 'prob_nothing', 'patch-newer': 'prob_patch_newer',
  'patch-mismatch': 'prob_patch_mismatch', 'other-pack': 'prob_other_pack', 'launcher-missing': 'prob_launcher_missing',
  'game-running': 'prob_game_running', 'game-unsure': 'prob_game_unsure', 'world-invalid': 'prob_world', 'world-several': 'prob_world_several',
  'world-open': 'prob_world_open', 'world-old': 'prob_world_old', 'world-bedrock': 'prob_world_bedrock', 'world-large': 'prob_world_large',
  'world-limit': 'prob_world_limit', 'world-changed': 'prob_world_changed', 'world-destination': 'prob_world_destination',
  'refused-program': 'prob_refused_program', 'refused-path': 'prob_refused_path', 'refused-encrypted': 'prob_refused_encrypted',
  'refused-bomb': 'prob_refused_size', 'refused-size': 'prob_refused_size', 'refused-format': 'prob_refused_format', 'refused-other': 'prob_refused_format',
};

export const moreWords = {
  // A map's translation from moru.gg
  sharedMapTitle: ['moru.gg에 이 맵의 번역이 있어요', 'moru.gg has a translation of this map', 'moru.gg にこのマップの翻訳があります', 'moru.gg 上有此地图的翻译'],
  sharedMapPartTitle: ['moru.gg에 다른 버전의 번역이 있어요', 'moru.gg has a translation of another version', 'moru.gg に別バージョンの翻訳があります', 'moru.gg 上有其他版本的翻译'],
  sharedMapFit: ['이 맵에 맞는 줄', 'Lines that fit this map', 'このマップに合う行', '适用于此地图的行'],
  sharedMapLeft: ['남은 줄', 'Lines left', '残りの行', '剩余行'],
  sharedMapDownloads: ['받은 횟수', 'Downloads', '入手回数', '下载次数'],
  sharedMapTake: ['받아서 맵 사본 만들기', 'Make a translated copy', '受け取ってコピーを作る', '获取并生成译后副本'],
  sharedMapTakePart: ['있는 번역만 받기', 'Take what is there', 'ある分だけ受け取る', '只获取现有译文'],
  sharedMapRest: ['남은 {n}줄만 번역', 'Translate the {n} lines left', '残り {n} 行だけ翻訳', '只翻译剩余 {n} 行'],
  sharedMapTaking: ['맵 사본을 만들고 있어요', 'Making the translated copy', 'マップのコピーを作っています', '正在生成地图副本'],
  // Why a line stayed in the source language
  reason_no_answer: ['쓸 만한 답이 없었어요', 'No usable answer', '使える答えがなかった', '没有可用的回答'],
  reason_limit: ['한도에 닿았어요', 'Usage limit reached', '利用上限に到達', '达到额度上限'],
  reason_credit: ['크레딧이 부족했어요', 'Out of credit', 'クレジット不足', '余额不足'],
  reason_account: ['계정이 거절됐어요', 'Account refused', 'アカウントが拒否された', '账户被拒绝'],
  reason_unchanged: ['원문과 같아요', 'Same as the source', '原文と同じ', '与原文相同'],
  reason_name: ['정해 둔 이름과 달라요', 'A settled name differs', '決めた名前と違う', '与既定名称不一致'],
  reason_length: ['들어갈 자리보다 길어요', 'Too long for its place', '入る場所より長い', '超出可容纳长度'],
  reason_lines: ['줄 수가 달라요', 'Line breaks differ', '行数が違う', '行数不一致'],
  reason_marks: ['서식 기호나 변수가 달라요', 'Codes or placeholders differ', '書式コードや変数が違う', '格式代码或变量不一致'],
  reason_place: ['이 자리에는 쓸 수 없어요', 'Cannot be written there', 'この場所には書けない', '无法写入此处'],
  reason_source_changed: ['그사이 원문이 바뀌었어요', 'The source changed', '途中で原文が変わった', '原文已更改'],
  reason_other: ['검사를 통과하지 못했어요', 'Did not pass a check', '検査を通らなかった', '未通过检查'],
  // What a job took of a plan
  planSession: ['5시간 한도의 {n}%', '{n}% of the 5-hour limit', '5 時間枠の {n}%', '5 小时额度的 {n}%'],
  planWeek: ['주간 한도의 {n}%', '{n}% of the weekly limit', '週間枠の {n}%', '每周额度的 {n}%'],
  setLogs: ['기록 파일', 'Log files', 'ログファイル', '日志文件'],
  takenTitle: ['moru.gg에서 받은 번역이에요', 'This translation came from moru.gg', 'moru.gg から受け取った翻訳です', '此译文来自 moru.gg'],
  stage_place_map: ['맵 사본 만들기', 'Making the map copy', 'マップのコピー作成', '生成地图副本'],
} satisfies Record<string, Entry>;
