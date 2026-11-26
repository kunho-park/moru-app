import type { Locale } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  title: ['인스턴스에 바로 적용', 'Apply to instance', 'インスタンスに直接適用', '直接应用到实例'],
  apply: ['적용', 'Apply', '適用', '应用'],
  reapply: ['다시 적용', 'Apply again', '再適用', '重新应用'],
  undo: ['되돌리기', 'Undo', '元に戻す', '撤销'],
  applying: ['적용하는 중', 'Applying', '適用中', '正在应用'],
  undoing: ['되돌리는 중', 'Undoing', '元に戻し中', '正在撤销'],
  checking: ['인스턴스 확인 중', 'Checking instance', 'インスタンスを確認中', '正在检查实例'],
  applied: ['적용됨', 'Applied', '適用済み', '已应用'],
  undone: ['되돌림', 'Undone', '元に戻した', '已撤销'],
  gameLanguage: ['게임 언어', 'Game language', 'ゲームの言語', '游戏语言'],
  packOn: ['리소스 팩 켜짐', 'Resource pack on', 'リソースパック有効', '资源包已启用'],
  packInGame: ['리소스 팩: 게임에서 켜기', 'Resource pack: turn on in game', 'リソースパック：ゲーム内で有効化', '资源包：在游戏中启用'],
  created: ['새 파일', 'New files', '新しいファイル', '新文件'],
  replaced: ['바꾼 파일', 'Replaced', '置き換えたファイル', '已替换'],
  kept: ['적용 뒤 바뀌어 그대로 둔 파일', 'Changed since, kept', '適用後に変更されたため残したファイル', '应用后有改动而保留的文件'],
  datapackLoader: ['데이터팩 · {loader}', 'Datapack · {loader}', 'データパック · {loader}', '数据包 · {loader}'],
  datapackWorlds: ['데이터팩 · 월드 {n}개', 'Datapack · {n} worlds', 'データパック · ワールド {n} 個', '数据包 · {n} 个世界'],
  datapackManual: ['데이터팩 · 새 월드는 직접 추가', 'Datapack · add to new worlds yourself', 'データパック · 新しいワールドには手動で追加', '数据包 · 新世界需手动添加'],
  behind: ['적용 뒤 번역 바뀜', 'Translation changed since', '適用後に翻訳を変更', '应用后翻译有更改'],
  running: ['게임 실행 중', 'Game running', 'ゲーム実行中', '游戏运行中'],
  recheck: ['다시 확인', 'Check again', '再確認', '重新检查'],
  closedQuestion: ['게임을 닫았나요?', 'Is the game closed?', 'ゲームを閉じましたか？', '游戏已关闭吗？'],
  closedApply: ['닫았어요 · 적용', 'Closed · Apply', '閉じた · 適用', '已关闭 · 应用'],
  closedUndo: ['닫았어요 · 되돌리기', 'Closed · Undo', '閉じた · 元に戻す', '已关闭 · 撤销'],
  otherJob: ['다른 작업 적용됨', 'Another job applied', '別の作業を適用済み', '已应用其他任务'],
  noInstance: ['인스턴스 없음', 'No instance', 'インスタンスなし', '无实例'],
  moved: ['인스턴스 폴더가 옮겨졌거나 바뀌었어요.', 'The instance folder moved or was replaced.', 'インスタンスのフォルダーが移動したか置き換えられました。', '实例文件夹已被移动或替换。'],
} satisfies Record<string, readonly [string, string, string, string]>;

export type ApplyCopy = Record<keyof typeof words, string>;

export function applyCopy(locale: Locale): ApplyCopy {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as ApplyCopy;
}
