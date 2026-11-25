import type { Locale } from './ipc';

export type WorldKind = 'sign' | 'hanging_sign' | 'book_page' | 'display_text' | 'item_name' | 'item_lore';
export type WorldField = { id: string; kind: WorldKind; part: number | null; source: string };
export type WorldScan = {
  world: string;
  digest: string;
  regions: number;
  chunks: number;
  unsupported: { compression: number; external: boolean; count: number }[];
  fields: WorldField[];
};
export type WorldChange = { id: string; text: string };
export type WorldProposal = { changes: WorldChange[]; provider_error: string | null };

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
const words = {
  choose: ['월드 폴더 고르기', 'Choose world folder', 'ワールドフォルダーを選択', '选择世界文件夹'],
  closed: ['마인크래프트에서 닫은 Java 월드 폴더를 골라 주세요.', 'Close the Java world in Minecraft before selecting its folder.', 'Minecraft で閉じた Java 版ワールドのフォルダーを選んでください。', '请先在 Minecraft 中关闭 Java 版世界，再选择其文件夹。'],
  scope: ['표지판 · 독서대의 책 · 디스플레이와 액자', 'Signs · lectern books · displays and item frames', '看板・書見台の本・ディスプレイと額縁', '告示牌 · 讲台书籍 · 展示实体和物品展示框'],
  local: ['원본은 그대로 두고 복사본만 저장해요. 월드 파일은 업로드하지 않아요.', 'Only the copy is edited. World files are never uploaded.', '変更するのはコピーだけです。ワールドのファイルはアップロードしません。', '只修改副本，不上传世界文件。'],
  scan: ['월드 읽는 중', 'Reading world', 'ワールドを読み込み中', '正在读取世界'],
  regions: ['리전 파일', 'Region files', 'リージョンファイル', '区域文件'],
  chunks: ['청크', 'Chunks', 'チャンク', '区块'],
  empty: ['번역할 수 있는 월드 문구가 없어요.', 'No supported world text found.', '翻訳できるワールドのテキストが見つかりません。', '未找到可翻译的世界文本。'],
  unsupported: ['지원하지 않는 청크는 그대로 복사해요.', 'Unsupported chunks are copied unchanged.', '未対応のチャンクはそのままコピーします。', '不支持的区块将原样复制。'],
  external: ['외부 청크', 'External chunk', '外部チャンク', '外部区块'],
  compression: ['미지원 압축 방식', 'Unsupported compression', '未対応の圧縮方式', '不支持的压缩方式'],
  translate: ['월드 문구 번역', 'Translate world text', 'ワールドの文言を翻訳', '翻译世界文本'],
  manual: ['직접 고치기', 'Edit without a model', 'モデルを使わず編集', '不使用模型，手动编辑'],
  translating: ['월드 문구 번역 중', 'Translating world text', 'ワールドの文言を翻訳中', '正在翻译世界文本'],
  privacy: ['찾은 문구만 모델로 보내요. 이 문구를 보낼 권한이 있는지 확인해 주세요.', 'Only detected text is sent. Make sure you have permission to send it to this model.', '検出したテキストだけを送信します。このモデルへの送信が許可されていることを確認してください。', '仅发送检测到的文本。请确认你有权将这些文本发送给此模型。'],
  review: ['복사본에 넣을 번역을 골라 주세요.', 'Choose which translations to apply to the copy.', 'コピーに反映する翻訳を選んでください。', '请选择要应用到副本的译文。'],
  noProposal: ['번역 제안 없음 · 직접 입력 가능', 'No suggestion · edit manually', '翻訳候補なし・手動入力可', '无翻译建议 · 可手动输入'],
  noProposals: ['쓸 수 있는 번역 제안이 없어요. 다시 시도하거나 번역문을 직접 넣어 주세요.', 'No usable suggestions. Try again or enter translations manually.', '使える翻訳候補がありません。再試行するか、翻訳を手動で入力してください。', '没有可用的翻译建议。请重试或手动输入译文。'],
  providerError: ['모델 응답을 끝까지 받지 못했어요.', 'The model did not finish responding.', 'モデルの応答を最後まで受信できませんでした。', '未收到模型的完整响应。'],
  sign: ['표지판', 'Sign', '看板', '告示牌'],
  hanging_sign: ['매다는 표지판', 'Hanging sign', '吊り看板', '悬挂式告示牌'],
  book_page: ['독서대 책 페이지', 'Lectern book page', '書見台の本のページ', '讲台书页'],
  display_text: ['디스플레이 문구', 'Display text', 'ディスプレイのテキスト', '展示文本'],
  item_name: ['표시 이름', 'Displayed name', '表示名', '显示名称'],
  item_lore: ['아이템 설명', 'Item lore', 'アイテムの説明', '物品描述'],
  destination: ['출력 폴더 고르고 복사본 만들기', 'Choose output folder and create copy', '保存先を選んでコピーを作成', '选择输出文件夹并创建副本'],
  copying: ['월드 복사본 만드는 중', 'Creating world copy', 'ワールドのコピーを作成中', '正在创建世界副本'],
  done: ['월드 복사본을 만들었어요.', 'World copy created.', 'ワールドのコピーを作成しました。', '世界副本已创建。'],
  'world-invalid': ['Java 월드 폴더의 level.dat를 확인해 주세요.', 'Choose a Java world folder with a valid level.dat.', '有効な level.dat のある Java 版ワールドのフォルダーを選んでください。', '请选择包含有效 level.dat 的 Java 版世界文件夹。'],
  'world-open': ['월드를 사용 중이에요. 마인크래프트를 닫고 다시 시도해 주세요.', 'The world is in use. Close Minecraft and try again.', 'ワールドは使用中です。Minecraft を閉じて再試行してください。', '世界正在使用中。请关闭 Minecraft 后重试。'],
  'world-lock-format': ['이 세션 잠금으로는 닫힌 상태를 확인할 수 없어요. 게임을 닫고 다른 위치에 푼 백업을 골라 주세요.', 'This session lock cannot verify that the world is closed. Close Minecraft and select an extracted backup.', 'このセッションロックではワールドが閉じているか確認できません。Minecraft を閉じ、展開したバックアップを選んでください。', '此会话锁无法确认世界已关闭。请关闭 Minecraft 并选择解压后的备份。'],
  'world-changed': ['월드가 바뀌었어요. 월드 폴더를 다시 골라 주세요.', 'The world changed. Choose its folder again.', 'ワールドが変更されました。フォルダーを選び直してください。', '世界已更改，请重新选择其文件夹。'],
  'world-destination': ['월드 밖에 있는 폴더를 골라 주세요. 같은 이름의 복사본은 덮어쓰지 않아요.', 'Choose a folder outside any world. An existing copy will not be replaced.', 'ワールドの外にあるフォルダーを選んでください。同名のコピーは上書きしません。', '请选择世界之外的文件夹。不会覆盖同名副本。'],
  'world-limit': ['월드 크기나 문구 수가 지원 한도를 넘었어요.', 'This world exceeds the supported size or text limit.', 'ワールドのサイズまたはテキスト数が上限を超えています。', '该世界超出了支持的大小或文本数量限制。'],
  'world-text': ['문구를 읽을 수 없거나 줄 길이, 쪽 크기, 서식이 맞지 않아요.', 'A field could not be read, or its length or formatting is invalid.', '読み込めない文言があるか、長さ・ページサイズ・書式が不正です。', '无法读取部分文本，或文本的长度、页面大小、格式有误。'],
  'world-model': ['번역 모델이 바뀌었어요. 사용할 모델을 확인해 주세요.', 'The translation model changed. Check the model before continuing.', '翻訳モデルが変わりました。使用するモデルを確認してください。', '翻译模型已更改，请确认要使用的模型。'],
} satisfies Record<string, readonly [string, string, string, string]>;

export function worldText(locale: Locale) {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as Record<keyof typeof words, string>;
}

export const maxUnits: Record<WorldKind, number> = {
  sign: 90, hanging_sign: 60, book_page: 1024, display_text: 2048, item_name: 256, item_lore: 256,
};
