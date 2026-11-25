import type { Key } from './copy';

/** Slash commands: English name, Korean name, label. */
export const actions = [
  ['translate', '번역', 'start'], ['folder', '폴더', 'chooseFolder'], ['scan', '확인', 'scan'],
  ['packs', '모드팩', 'installedPacks'],
  ['pause', '일시정지', 'pause'], ['resume', '이어서', 'resume'], ['review', '검수', 'review'],
  ['export', '내보내기', 'export'], ['publish', '올리기', 'publish'], ['logs', '로그', 'log'],
  ['models', '모델', 'models'], ['settings', '설정', 'settings'], ['account', '로그인', 'discord'],
  ['pictures', '이미지', 'pictures'], ['world', '월드', 'world'],
  ['toolbox', '도구', 'toolbox'],
] as const satisfies readonly (readonly [string, string, Key])[];
export type Command = typeof actions[number][0];

/** Ctrl/⌘ + key. */
export const shortcuts: Partial<Record<Command, string>> = { review: '2', export: 'E', publish: 'U', pause: '.', models: 'M', settings: ',' };

/** Commands whose name starts with the typed `/text`, an exact name first. */
export function matchCommands(input: string, available: readonly Command[]): Command[] {
  const typed = input.toLowerCase();
  if (!typed.startsWith('/') || /\s/.test(typed)) return [];
  const hits = actions.filter(([id, ko]) => available.includes(id) && (`/${id}`.startsWith(typed) || `/${ko}`.startsWith(typed)));
  const exact = hits.find(([id, ko]) => typed === `/${id}` || typed === `/${ko}`);
  return (exact ? [exact, ...hits.filter(action => action !== exact)] : hits).map(([id]) => id);
}

/** What Enter runs: a command named exactly, else the only available match. */
export function resolveCommand(input: string, available: readonly Command[]): Command | null {
  const typed = input.trim().toLowerCase();
  const exact = actions.find(([id, ko]) => typed === `/${id}` || typed === `/${ko}`);
  if (exact) return exact[0];
  const hits = matchCommands(typed, available);
  return hits.length === 1 ? hits[0]! : null;
}

/** A label that only repeats the command's name says nothing; drop it. */
export function commandDetail(name: string, label: string): string | null {
  const [a, b] = [name, label].map(text => text.toLocaleLowerCase().replace(/[\s·]+/g, '')) as [string, string];
  return !b || b.startsWith(a) || a.startsWith(b) ? null : label;
}
