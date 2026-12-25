import type { Locale, MapInfo, MapReason, MapScene } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
type Words = readonly [string, string, string, string];

const words = {
  map: ['맵', 'Map', 'マップ', '地图'],
  chooseFolder: ['월드 폴더 고르기', 'Choose world folder', 'ワールドフォルダーを選択', '选择世界文件夹'],
  chooseZip: ['ZIP 고르기', 'Choose ZIP', 'ZIP を選択', '选择 ZIP'],
  regions: ['리전 파일', 'Region files', 'リージョンファイル', '区域文件'],
  sources: ['찾은 문구', 'Text found', '見つかった文言', '找到的文本'],
  left: ['원문으로 두는 문구', 'Kept in the source language', '原文のまま残す文言', '保留原文的文本'],
  places: ['{n}곳', '{n} places', '{n} か所', '{n} 处'],
  saveFolder: ['월드 폴더로 저장', 'Save as a world folder', 'ワールドフォルダーとして保存', '保存为世界文件夹'],
  saveZip: ['ZIP으로 저장', 'Save as a ZIP', 'ZIP として保存', '保存为 ZIP'],
  savePack: ['리소스팩만 저장', 'Save resource pack only', 'リソースパックだけ保存', '仅保存资源包'],
  packOnlyTitle: ['리소스팩만', 'Resource pack only', 'リソースパックのみ', '仅资源包'],
  wayCopyTitle: ['맵 수정', 'Change the map', 'マップを修正', '修改地图'],
  packOnlyLabel: ['원본 맵 그대로 · 서버에서도', 'Untouched map · works on servers', '元のマップのまま・サーバーでも', '不改原地图 · 服务器可用'],
  packOnlyCoverage: ['{total}줄 중 {covered}줄', '{covered} of {total} {total|line|lines}', '{total} 行中 {covered} 行', '共 {total} 行中 {covered} 行'],
  recommended: ['추천', 'Recommended', 'おすすめ', '推荐'],
  saving: ['번역한 맵 저장 중', 'Saving the translated map', '翻訳したマップを保存中', '正在保存译后地图'],
  saved: ['번역한 맵을 저장했어요', 'Translated map saved', '翻訳したマップを保存しました', '译后地图已保存'],
  translatedLines: ['번역한 줄', 'Translated lines', '翻訳した行', '已译行数'],
  translatedPictures: ['번역한 그림', 'Translated pictures', '翻訳した画像', '已译图片'],
  pictureCount: ['{n}장', '{n} {n|picture|pictures}', '{n} 枚', '{n} 张'],
} satisfies Record<string, Words>;

/** What holds a text, by the names a scan counts under. */
const sources: Record<string, Words> = {
  signs: ['표지판', 'Signs', '看板', '告示牌'],
  book_titles: ['책 제목', 'Book titles', '本のタイトル', '书名'],
  book_pages: ['책 페이지', 'Book pages', '本のページ', '书页'],
  item_names: ['아이템 이름', 'Item names', 'アイテム名', '物品名称'],
  item_lore: ['아이템 설명', 'Item lore', 'アイテムの説明文', '物品描述'],
  entity_names: ['몹·주민 이름', 'Mob and villager names', 'モブ・村人の名前', '生物和村民名称'],
  container_names: ['상자 이름', 'Container names', 'コンテナ名', '容器名称'],
  text_displays: ['글자 표시', 'Text displays', 'テキスト表示', '文本展示'],
  command_blocks: ['명령 블록', 'Command blocks', 'コマンドブロック', '命令方块'],
  functions: ['함수', 'Functions', '関数', '函数'],
  advancements: ['발전 과제', 'Advancements', '進捗', '进度'],
  dialogs: ['대화 상자', 'Dialogs', 'ダイアログ', '对话框'],
  descriptions: ['데이터팩 설명', 'Data pack descriptions', 'データパックの説明', '数据包描述'],
  level: ['맵 이름·점수판·보스바', 'Map name, scoreboard, boss bars', 'マップ名・スコアボード・ボスバー', '地图名称、记分板、Boss 栏'],
  storage: ['명령어 저장소', 'Command storage', 'コマンドストレージ', '命令存储'],
  resources: ['리소스팩의 글', 'Texts of the resource pack', 'リソースパックの文言', '资源包中的文本'],
  picture: ['그림', 'Picture', '画像', '图片'],
  pictures: ['그림', 'Pictures', '画像', '图片'],
};

/** Why a text is never translated. */
const reasons: Record<MapReason, Words> = {
  command: ['명령어가 찾는 이름', 'A command looks for this name', 'コマンドが探す名前', '命令会查找此名称'],
  unread_command: ['읽지 못한 명령어에 있는 이름', 'In a command that could not be read', '読み取れないコマンド内の名前', '位于无法读取的命令中'],
  stored: ['맵이 저장해 비교하는 문구', 'Stored by the map, maybe to compare', 'マップが保存して比較する文言', '地图会存储并可能用于比较'],
  texture: ['리소스팩이 쓰는 이름', 'The resource pack uses this name', 'リソースパックが使う名前', '资源包使用此名称'],
  unread_chunks: ['읽지 못한 청크에도 있을 수 있는 이름', 'May also be in unreadable chunks', '読み込めないチャンクにもある可能性', '可能也在无法读取的区块中'],
  game: ['게임이 따로 쓰는 이름', 'The game uses this name', 'ゲームが特別に使う名前', '游戏有特殊用途的名称'],
  argument: ['맵이 다른 명령어로 넘기는 문구', 'The map passes it on to other commands', 'マップが別のコマンドに渡す文言', '地图会传给其他命令的文字'],
  disabled: ['맵에서 꺼 둔 데이터팩의 글', 'In a data pack that is turned off', 'オフになっているデータパックの文言', '位于已关闭的数据包中'],
  score: ['점수를 세는 명령어가 쓰는 이름', 'Commands count scores by this name', 'スコアを数えるコマンドが使う名前', '记分命令使用此名称'],
  drawn: ['글자 하나하나가 그림인 문구', 'Each letter is a picture', '一文字ずつが画像の文言', '每个字母都是图片的文字'],
};

/** Errors by their code: the cause, and what to do. */
export const mapCauses = {
  'world-large': ['맵이 손상된 것 같아요. 풀었을 때 크기가 터무니없이 큰 파일이 들어 있어요.', 'This map looks damaged: a file in it would unpack to an impossible size.', 'マップが壊れているようです。展開すると異常に大きくなるファイルが入っています。', '地图似乎已损坏：其中有文件解压后大小异常。'],
  'world-invalid': ['Java 월드가 아니에요. level.dat이 든 폴더나 ZIP을 골라 주세요.', 'This is not a Java world. Choose a folder or ZIP that has level.dat.', 'Java 版のワールドではありません。level.dat のあるフォルダーか ZIP を選んでください。', '这不是 Java 版世界。请选择包含 level.dat 的文件夹或 ZIP。'],
  'world-bedrock': ['베드락 월드예요. Java 에디션 맵을 골라 주세요.', 'This is a Bedrock world. Choose a Java Edition map.', '統合版のワールドです。Java 版のマップを選んでください。', '这是基岩版世界。请选择 Java 版地图。'],
  'world-several': ['월드가 여러 개예요. 번역할 월드 폴더 하나를 골라 주세요.', 'There are several worlds here. Choose one world folder.', 'ワールドが複数あります。翻訳するワールドのフォルダーを 1 つ選んでください。', '这里有多个世界。请选择其中一个世界文件夹。'],
  'world-old': ['1.2 이전 월드예요. 최신 마인크래프트에서 한 번 연 뒤 다시 골라 주세요.', 'This world is from before 1.2. Open it once in a newer Minecraft, then choose it again.', '1.2 より前のワールドです。新しい Minecraft で一度開いてから選び直してください。', '这是 1.2 之前的世界。请先用较新的 Minecraft 打开一次，再重新选择。'],
  'world-open': ['마인크래프트가 이 월드를 쓰고 있어요. 월드를 닫고 다시 시도해 주세요.', 'Minecraft has this world open. Close it and try again.', 'Minecraft がこのワールドを使用中です。閉じてから再試行してください。', 'Minecraft 正在使用此世界。请关闭后重试。'],
  'world-changed': ['읽는 동안 맵 파일이 바뀌었어요. 마인크래프트를 닫고 다시 시도해 주세요.', 'The map changed while it was read. Close Minecraft and try again.', '読み込み中にマップのファイルが変わりました。Minecraft を閉じて再試行してください。', '读取期间地图文件发生了变化。请关闭 Minecraft 后重试。'],
  'world-limit': ['맵이 너무 커요. 파일 20만 개, 64GB까지 읽을 수 있어요.', 'The map is too large: up to 200,000 files and 64 GB can be read.', 'マップが大きすぎます。読み込めるのは 20 万ファイル、64 GB までです。', '地图过大。最多可读取 20 万个文件、64 GB。'],
  'world-destination': ['여기에는 저장할 수 없어요. 맵 밖에 있는 다른 폴더를 골라 주세요.', 'The copy can’t be saved here. Choose another folder outside the map.', 'ここには保存できません。マップの外にある別のフォルダーを選んでください。', '无法保存到此处。请选择地图之外的其他文件夹。'],
  'map-pack-gone': ['고른 리소스팩을 찾지 못했어요. 파일이 옮겨졌거나 지워진 것 같아요. 다시 골라 주세요.', 'The chosen resource pack could not be found. It may have moved or been deleted.', '選んだリソースパックが見つかりません。移動または削除されたようです。', '找不到所选的资源包。文件可能已被移动或删除。'],
  'map-pack-invalid': ['리소스팩이 아니에요. pack.mcmeta가 든 폴더나 ZIP을 골라 주세요.', 'This is not a resource pack. Choose a folder or ZIP that has pack.mcmeta.', 'リソースパックではありません。pack.mcmeta のあるフォルダーか ZIP を選んでください。', '这不是资源包。请选择包含 pack.mcmeta 的文件夹或 ZIP。'],
  'map-pack-large': ['리소스팩이 너무 크거나 손상된 것 같아요. 파일 크기를 확인해 주세요.', 'This resource pack is too large or looks damaged.', 'リソースパックが大きすぎるか、壊れているようです。', '资源包过大或似乎已损坏。'],
} satisfies Record<string, Words>;

/** Lists of a map's rows, by the first part of their path. */
const lists: Record<string, Words> = {
  names: ['이름', 'Names', '名前', '名称'],
  items: sources.item_lore!,
  books: ['책', 'Books', '本', '书'],
  level: sources.level!,
  storage: sources.storage!,
  resources: sources.resources!,
  signs: sources.signs!,
  displays: sources.text_displays!,
  commands: sources.command_blocks!,
  functions: sources.functions!,
  advancements: sources.advancements!,
  dialogs: sources.dialogs!,
  descriptions: sources.descriptions!,
  pictures: sources.pictures!,
  languages: ['언어 파일', 'Language files', '言語ファイル', '语言文件'],
};

/** Compact kind names for `ways[].stays` summaries (e.g. 「표지판 41 · 책 12쪽 · 명령 87」). */
const stayNames: Record<string, Words> = {
  signs: ['표지판', 'Signs', '看板', '告示牌'],
  books: ['책', 'Books', '本', '书'],
  names: ['이름', 'Names', '名前', '名称'],
  items: ['아이템', 'Items', 'アイテム', '物品'],
  commands: ['명령', 'Commands', 'コマンド', '命令'],
  functions: ['함수', 'Functions', '関数', '函数'],
  displays: ['글자 표시', 'Displays', 'テキスト表示', '文本展示'],
  dialogs: ['대화 상자', 'Dialogs', 'ダイアログ', '对话框'],
  advancements: ['발전 과제', 'Advancements', '進捗', '进度'],
  descriptions: ['설명', 'Descriptions', '説明', '说明'],
  level: ['점수판·보스바', 'Level UI', 'スコア・ボスバー', '记分板·Boss栏'],
  storage: ['저장소', 'Storage', 'ストレージ', '命令存储'],
  resources: ['리소스팩', 'Resource pack', 'リソースパック', '资源包'],
  pictures: ['그림', 'Pictures', '画像', '图片'],
  languages: ['언어 파일', 'Language files', '言語ファイル', '语言文件'],
};

const stayMore: Words = ['외 {n}줄', '+{n} more', 'ほか {n} 行', '其余 {n} 行'];

const dimensions: Record<string, Words> = {
  overworld: ['오버월드', 'Overworld', 'オーバーワールド', '主世界'],
  the_nether: ['네더', 'Nether', 'ネザー', '下界'],
  the_end: ['엔드', 'End', 'エンド', '末地'],
};

export type MapText = Record<keyof typeof words, string>;
export function mapText(locale: Locale): MapText {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as MapText;
}

/** 「표지판 · 오버월드」 for `level.dat!/signs/overworld`; null for a real file. */
export function mapList(path: string, locale: Locale): string | null {
  const [root, inside] = path.split('!/', 2);
  if (root !== 'level.dat' || !inside) return null;
  const [list = '', ...rest] = inside.split('/');
  const name = Object.hasOwn(lists, list) ? lists[list]![index[locale]] : list;
  // A data pack and its namespace often share a name.
  const where = [...new Set(rest)].map(part => Object.hasOwn(dimensions, part) ? dimensions[part]![index[locale]] : part);
  return [name, ...where].join(' · ');
}

/** What a map holds, the most common first. */
export function mapSources(map: Pick<MapInfo, 'sources'>, locale: Locale): { label: string; count: number }[] {
  return Object.entries(map.sources)
    .map(([source, count]) => ({ label: Object.hasOwn(sources, source) ? sources[source]![index[locale]] : source, count }))
    .sort((a, b) => b.count - a.count);
}

/** Rows that stay in the source language, sorted largest first, formatted as concise kind + count pairs. */
export function mapStayItems(stays: Record<string, number>, locale: Locale): { key: string; label: string; count: number; text: string }[] {
  const num = new Intl.NumberFormat(locale);
  const col = index[locale];
  return Object.entries(stays)
    .filter(([, count]) => count > 0)
    .sort((a, b) => b[1] - a[1])
    .map(([key, count]) => {
      const label = Object.hasOwn(stayNames, key)
        ? stayNames[key]![col]
        : Object.hasOwn(lists, key) ? lists[key]![col] : key;
      const formatted = num.format(count);
      const text = key === 'books' && locale === 'ko' ? `${label} ${formatted}쪽` : `${label} ${formatted}`;
      return { key, label, count, text };
    });
}

/** Trailing "+N more" count when `items` exceeds `limit`, else empty string. */
export function mapStayTail(items: readonly { count: number }[], locale: Locale, limit = 4): string {
  if (items.length <= limit) return '';
  const rest = items.slice(limit).reduce((sum, item) => sum + item.count, 0);
  return stayMore[index[locale]].replace('{n}', new Intl.NumberFormat(locale).format(rest));
}

/** One concise line for `stays`, capped to `limit` kinds with a remaining-lines tail. */
export function mapStayLine(stays: Record<string, number>, locale: Locale, limit = 4): string {
  const items = mapStayItems(stays, locale);
  if (!items.length) return '';
  if (items.length <= limit) return items.map(item => item.text).join(' · ');
  return `${items.slice(0, limit).map(item => item.text).join(' · ')} ${mapStayTail(items, locale, limit)}`;
}

/** Top two untranslated kind labels joined by a middot (e.g. 「표지판·책」) for upgrade prompts. */
export function mapStayKinds(stays: Record<string, number>, locale: Locale): string {
  const items = mapStayItems(stays, locale);
  return items.slice(0, 2).map(item => item.label).join(locale === 'en' ? ' & ' : '·');
}

export function unreadableChunks(map: Pick<MapInfo, 'unreadable'>): number {
  return Object.values(map.unreadable.compressions).reduce((sum, count) => sum + count, map.unreadable.damaged_chunks);
}

export function mapReason(reason: MapReason, locale: Locale): string {
  return Object.hasOwn(reasons, reason) ? reasons[reason][index[locale]] : reason;
}

/** An error's cause and way out, in the person's language; null when it is not about a map. */
export function mapCause(detail: string, locale: Locale): string | null {
  const code = /^((?:world|map-pack)-[a-z]+):/.exec(detail)?.[1];
  return code && Object.hasOwn(mapCauses, code) ? mapCauses[code as keyof typeof mapCauses][index[locale]] : null;
}

/** 「표지판 · 120 64 -30」: where a map shows a scene; null when nothing says it. */
export function sceneName({ shown }: MapScene, locale: Locale): string | null {
  const place = shown?.[0];
  if (!place) return null;
  const holder = Object.hasOwn(sources, place.holder) ? sources[place.holder]![index[locale]] : place.holder;
  const at = place.at ?? place.block?.at;
  const world = place.dimension ?? place.block?.dimension;
  const named = world?.replace('minecraft:', '');
  const dimension = named && named !== 'overworld' ? Object.hasOwn(dimensions, named) ? dimensions[named]![index[locale]] : named : null;
  const file = place.file?.split('/').slice(-2).join('/').replace(/\.[^.]+$/, '');
  return [holder, dimension, at?.join(' ') ?? file].filter(Boolean).join(' · ');
}
