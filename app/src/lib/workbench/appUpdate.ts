import type { Locale, UpdateView } from './ipc';

const index = { ko: 0, en: 1, ja: 2, 'zh-CN': 3 } as const satisfies Record<Locale, number>;
const words = {
  update: ['업데이트', 'Update', 'アップデート', '更新'],
  restart: ['다시 시작', 'Restart', '再起動', '重新启动'],
  installing: ['설치 중', 'Installing', 'インストール中', '正在安装'],
  publishing: ['올리는 중', 'Publishing', '公開中', '发布中'],
  applying: ['적용하는 중', 'Applying', '適用中', '正在应用'],
  translating: ['번역 중', 'Translating', '翻訳中', '翻译中'],
  working: ['작업 중', 'Working', '作業中', '处理中'],
  failed: ['업데이트를 설치하지 못했어요.', 'Could not install the update.', 'アップデートをインストールできませんでした。', '未能安装更新。'],
} satisfies Record<string, readonly [string, string, string, string]>;

export type UpdateCopy = Record<keyof typeof words, string>;

export function updateCopy(locale: Locale): UpdateCopy {
  const column = index[locale] ?? 0;
  return Object.fromEntries(Object.entries(words).map(([key, values]) => [key, values[column]])) as UpdateCopy;
}

/** The title bar chip, once an update is downloaded. While work a restart
 * would cut short runs, it waits and names that work. */
export function updateChip(view: UpdateView | null, installing: boolean, text: UpdateCopy): { label: string; waiting: boolean } | null {
  if (view?.phase !== 'ready') return null;
  const status = installing ? text.installing : view.blocked ? text[view.blocked] : text.restart;
  return { label: `${text.update} · ${status}`, waiting: installing || view.blocked !== null };
}
