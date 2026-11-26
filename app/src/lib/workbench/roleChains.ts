import type { ModelRole, Settings } from './ipc';
import { isLocalModel } from './providers';

/** `fallbacks` once each role in `models` has that model: a role keeps the other models on its
 * model's side, local or cloud, as the app requires; an empty role keeps none. */
export function fallbacksFor(fallbacks: Settings['fallbacks'], models: Partial<Record<ModelRole, string>>): NonNullable<Settings['fallbacks']> {
  const next = { ...fallbacks };
  for (const [role, model] of Object.entries(models) as [ModelRole, string][]) {
    const kept = model
      ? (fallbacks?.[role] ?? []).filter(id => id !== model && isLocalModel(id) === isLocalModel(model))
      : [];
    if (kept.length) next[role] = kept;
    else delete next[role];
  }
  return next;
}
