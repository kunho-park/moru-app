import type { LauncherId, Locale } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const;
const words = {
  installed: ['설치된 모드팩', 'Installed modpacks', 'インストール済みの Modpack', '已安装的整合包'],
  refresh: ['새로 찾기', 'Refresh', '再検索', '刷新'],
  retry: ['다시 시도', 'Retry', '再試行', '重试'],
  finding: ['설치된 모드팩 찾는 중', 'Finding installed modpacks', 'インストール済みの Modpack を検索中', '正在查找已安装的整合包'],
  attaching: ['모드팩 폴더 여는 중', 'Opening modpack folder', 'Modpack フォルダーを開いています', '正在打开整合包文件夹'],
  empty: ['찾은 모드팩 없음', 'No installed modpacks found', 'Modpack が見つかりません', '未找到已安装的整合包'],
  search: ['모드팩 이름 또는 런처', 'Modpack name or launcher', 'Modpack 名またはランチャー', '整合包名称或启动器'],
  failed: ['런처 작업을 마치지 못했어요.', 'The launcher action did not finish.', 'ランチャーの操作を完了できませんでした。', '未能完成启动器操作。'],
  manual: ['모드팩 폴더 직접 고르기', 'Choose a modpack folder manually', 'Modpack フォルダーを直接選択', '手动选择整合包文件夹'],
  roots: ['런처 폴더 설정', 'Launcher folders', 'ランチャーフォルダーの設定', '启动器文件夹设置'],
  defaultRoot: ['기본', 'Default', '既定', '默认'],
  customRoot: ['직접 지정', 'Custom', '指定済み', '自定义'],
  noRoot: ['폴더 미지정', 'No folder set', 'フォルダー未設定', '未设置文件夹'],
  chooseRoot: ['모드팩 보관 폴더 고르기', 'Choose modpack storage folder', 'Modpack 一覧フォルダーを選択', '选择整合包存放目录'],
  resetRoot: ['기본값으로', 'Reset to default', '既定に戻す', '恢复默认'],
} satisfies Record<string, readonly [string, string, string, string]>;

export function launcherText(locale: Locale) {
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[index[locale]]])) as Record<keyof typeof words, string>;
}

const launcherBrands = {
  curseforge: 'CurseForge',
  modrinth: 'Modrinth App',
  prism: 'Prism Launcher',
  multimc: 'MultiMC',
} satisfies Record<LauncherId, string>;

export function isLauncherId(id: string): id is LauncherId {
  return Object.hasOwn(launcherBrands, id);
}

export function launcherName(id: string): string {
  return isLauncherId(id) ? launcherBrands[id] : id;
}
