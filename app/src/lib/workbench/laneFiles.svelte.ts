import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import type { Locale } from './ipc';
import { mapList } from './mapCopy';
import type { WorkerRequest } from './workerTranscript';

type Progress = { done: number; total: number };

/** Index each reported file once on arrival, then only when its group changes. */
export class LaneFiles extends SvelteMap<string, Progress> {
  readonly pending = new SvelteSet<string>();
  readonly complete = new SvelteSet<string>();

  override set(path: string, progress: Progress): this {
    const previous = this.get(path);
    if (previous?.done === progress.done && previous.total === progress.total) return this;
    const complete = progress.done >= progress.total;
    if (!previous || (previous.done >= previous.total) !== complete) {
      const add = complete ? this.complete : this.pending;
      if (previous) (complete ? this.pending : this.complete).delete(path);
      add.add(path);
    }
    return super.set(path, progress);
  }

  override delete(path: string): boolean {
    this.pending.delete(path);
    this.complete.delete(path);
    return super.delete(path);
  }

  override clear(): void {
    this.pending.clear();
    this.complete.clear();
    super.clear();
  }
}

/** The set already has the right order. Skip only to the requested page and retain no hidden rows. */
export function lanePage(paths: ReadonlySet<string> | undefined, active: ReadonlyMap<string, unknown>, requested: number) {
  const size = 20;
  let count = paths?.size ?? 0;
  for (const path of active.keys()) if (paths?.has(path)) count--;
  const pages = Math.max(1, Math.ceil(count / size));
  const page = Math.min(requested, pages - 1);
  const visible: string[] = [];
  let skip = page * size;
  if (paths) for (const path of paths) {
    if (active.has(path)) continue;
    if (skip > 0) { skip--; continue; }
    visible.push(path);
    if (visible.length === size) break;
  }
  return { count, page, pages, visible };
}

const localeName = /^[a-z]{2,3}_[a-z]{2,4}$/i;

/** `Jade-1.20.1-forge-11.6.1.jar` → `Jade`: the scanner's own trim of versions and loaders. */
export function modName(jar: string): string {
  const stem = jar.replace(/\.[^.]+$/, '');
  return stem.replace(/[-_](?:forge|fabric|quilt|neoforge|mc|v?\d).*/i, '') || stem;
}

/** A lane is named after what a player knows: the mod's jar, the folder that holds
 * `lang/`, or the kind of content; a map's list of rows after what holds them. Never a bare `en_us.json`. */
export function laneName(path: string, locale: Locale = 'en'): string {
  const list = mapList(path, locale);
  if (list) return list;
  const archives = path.replaceAll('\\', '/').split('!/');
  const parts = (archives.at(-1) ?? '').split('/').filter(Boolean);
  const file = parts.at(-1) ?? path;
  const stem = file.replace(/\.[^.]+$/, '');
  const kind = parts.includes('patchouli_books') ? 'Patchouli'
    : parts.includes('ftbquests') ? 'FTB Quests'
    : parts.includes('oracle_index') ? 'Oracle Index'
    : parts.includes('ae2guide') || (parts.includes('guides') && /\.md$/i.test(file)) ? 'GuideME'
    : null;
  const jar = archives.length > 1 ? archives.at(-2)?.split('/').at(-1) : undefined;
  if (jar) return kind ? `${modName(jar)} · ${kind}` : modName(jar);
  if (kind === 'Patchouli') return [kind, parts[parts.indexOf('patchouli_books') + 1]].filter(Boolean).join(' · ');
  if (kind) return localeName.test(stem) ? kind : `${kind} · ${stem}`;
  if (parts[0] === 'resourcepacks' && parts.length > 2) return parts[1]!;
  const lang = parts.lastIndexOf('lang');
  if (lang > 0) return parts[lang - 1]!;
  const assets = parts.indexOf('assets');
  if (assets !== -1 && parts[assets + 1]) return parts[assets + 1]!;
  if (parts[0] === 'kubejs') return `KubeJS · ${stem}`;
  return localeName.test(stem) && parts.length > 1 ? parts.at(-2)! : file;
}

/** The bounded, request-correlated transcript is the authority on which files are active. */
export function laneActivity(rows?: readonly WorkerRequest[]) {
  const active = new Map<string, WorkerRequest[]>();
  const replies = new Map<string, WorkerRequest>();
  if (rows) for (const row of rows) {
    const path = row.task.file;
    if (row.status === 'active') {
      const group = active.get(path);
      if (group) group.push(row);
      else active.set(path, [row]);
    } else if (row.finishOrder > (replies.get(path)?.finishOrder ?? 0)) {
      replies.set(path, row);
    }
  }
  return { active, replies };
}
