import { SvelteMap, SvelteSet } from 'svelte/reactivity';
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

/** Names are derived from the task's real source path, including archive members. */
export function laneName(path: string): string {
  const member = path.replaceAll('\\', '/').split('!/').at(-1) ?? path;
  const parts = member.split('/');
  const last = parts.at(-1) || path;
  const assets = parts.indexOf('assets');
  if (assets !== -1 && parts[assets + 1]) return parts[assets + 1]!;
  if (parts.includes('ftbquests')) return `FTB Quests · ${last}`;
  if (parts.includes('patchouli_books')) return `Patchouli · ${last}`;
  return last;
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
