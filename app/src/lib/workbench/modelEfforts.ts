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
