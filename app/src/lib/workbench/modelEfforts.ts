import type { ModelEffort, Settings } from './ipc';

export type EffortChoice = ModelEffort | '';
export type EffortDrafts = Partial<Record<string, EffortChoice>>;
export type EffortRow = { id: string; value: EffortChoice; levels: readonly ModelEffort[] | undefined };

export function selectedEfforts(
  ids: readonly string[], saved: Settings['model_efforts'], drafts: EffortDrafts,
  levels: (id: string) => readonly ModelEffort[] | undefined,
): EffortRow[] {
  return [...new Set(ids.filter(Boolean))].map(id => ({ id, value: drafts[id] ?? saved[id] ?? '', levels: levels(id) }));
}

export function unavailableEffort(row: EffortRow): boolean {
  return row.value !== '' && !row.levels?.includes(row.value);
}

/** Merge only visible edits into the latest settings. Reject a draft if its catalogue changed. */
export function effortPatch(saved: Settings['model_efforts'], rows: readonly EffortRow[]): Partial<Pick<Settings, 'model_efforts'>> | null {
  let next: Settings['model_efforts'] | undefined;
  for (const row of rows) {
    if (row.value === (saved[row.id] ?? '')) continue;
    if (unavailableEffort(row)) return null;
    next ??= { ...saved };
    if (row.value) next[row.id] = row.value;
    else delete next[row.id];
  }
  return next ? { model_efforts: next } : {};
}
