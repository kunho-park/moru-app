import type { LauncherInstance } from './ipc';

export type PackIntent = { translate: boolean; query: string; explicit: boolean };

/** Parse local pack commands before a message is offered to a paid chat model. */
export function packIntent(text: string): PackIntent | null {
  const command = /^\/(번역|translate|모드팩|packs)(?:\s+(.+))?$/iu.exec(text);
  if (command) return { translate: /^(?:번역|translate)$/iu.test(command[1]!), query: (command[2] ?? '').trim(), explicit: true };
  if (/^(?:(?:내(?:가 설치한)?|설치된|설치한|내 컴퓨터의)\s*)?(?:런처\s*)?(?:모드팩|팩)(?:\s*목록)?\s*(?:을?\s*(?:보여\s*줘|보여\s*주세요|찾아\s*줘)|목록|리스트)[.!?]?$/u.test(text) ||
    /^(?:(?:show|list|find)\s+(?:my\s+)?(?:installed\s+)?(?:modpacks|packs)|(?:my\s+)?installed (?:modpacks|packs)|インストール済み(?:の)?\s*(?:Modpack|パック)(?:一覧|を表示)|(?:列出|查看)(?:已安装的?)?整合包)[.!?。！]?$/iu.test(text)) {
    return { translate: false, query: '', explicit: true };
  }
  const match = /^(?:translate\s+(.+)|翻译\s*(.+)|(.+?)\s*(?:を翻訳して|번역(?:해(?:\s*줘|\s*주세요)?|해줄래|해봐|하기)))[.!?。！]?$/iu.exec(text);
  if (!match) return null;
  let query = (match[1] ?? match[2] ?? match[3] ?? '').trim();
  const generic = /^(?:이\s*(?:모드팩|팩)|이거|this\s+(?:modpack|pack)|この\s*(?:modpack|パック)|这个整合包)$/iu.test(query);
  if (generic) return { translate: true, query: '', explicit: true };
  const explicit = /(?:\s*(?:모드팩|팩)(?:을|를)?$|^(?:the\s+)?(?:modpack|pack)\s+|(?:整合包|パック))/iu.test(query);
  query = query.replace(/\s+(?:모드팩|팩)(?:을|를)?$|^(?:the\s+)?(?:modpack|pack)\s+|^整合包\s*/iu, '').replace(/(?:을|를)$/u, '').trim();
  return query ? { translate: true, query, explicit } : null;
}

function normalized(name: string): string {
  return name.normalize('NFKC').toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
}

/** The launcher's folder of an instance; a nested `.minecraft` names its parent. */
export function instanceFolder(path: string): string {
  const parts = path.split(/[\\/]+/u).filter(Boolean);
  const last = parts.at(-1) ?? '';
  return parts.length > 1 && /^\.?minecraft$/iu.test(last) ? parts.at(-2)! : last;
}

/** Prefer a whole name; never resolve two launcher instances sharing the same name by accident.
 * A pack answers to its launcher name and to its folder name. */
export function matchingPacks(instances: readonly LauncherInstance[], query: string): LauncherInstance[] {
  const name = normalized(query);
  if (!name) return [];
  const named = instances.map(pack => ({ pack, names: [pack.name, instanceFolder(pack.path)].map(normalized) }));
  const exact = named.filter(({ names }) => names.includes(name));
  return (exact.length ? exact : named.filter(({ names }) => names.some(candidate => candidate.includes(name)))).map(({ pack }) => pack);
}

/** Whether `text` calls the pack by the name its launcher or its folder has. A longer word that only holds the name is another one's. */
export function isNamed(pack: Pick<LauncherInstance, 'name' | 'path'>, text: string): boolean {
  const said = text.normalize('NFKC').toLowerCase();
  return [pack.name, instanceFolder(pack.path)].some(name => {
    const words = name.normalize('NFKC').toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
    return words.join('').length > 1 && new RegExp(`(?<![a-z0-9])${words.join('[^\\p{L}\\p{N}]*')}(?![a-z0-9])`, 'u').test(said);
  });
}
