import type { Settings, TranslationDefaults } from './ipc';

/** The backend's defaults (`translation_defaults.rs`, pinned by its tests):
 * jobs started with these translate exactly as before the settings existed. */
export const translationDefaults: Readonly<TranslationDefaults> = Object.freeze({
  max_concurrent: null, batch_size: 30, max_batch_chars: 8000, max_refine: 2,
  use_graph: true, no_tm: false, speech_level: 'auto', term_style: 'auto',
  curate_terms: true, term_questions: true, reuse_previous: true, budget_usd: null, slow: false,
  skip_mods: ['jade', 'modernfix', 'craftpresence', 'kiwi', 'clumps', 'sodium', 'entityculling', 'fancymenu', 'chunky', 'bookshelf'],
  auto_resume: true,
});
export const compactDefault = true;
/** The ceiling `max_concurrent: null` stands for. */
export const autoConcurrency = 15;
/** Where a 직접 budget starts when 견적만큼 is turned off, in US dollars. */
export const fixedBudget = 5;
/** `[min, max, step]` the backend accepts; the live ceiling uses the first. */
export const limits = {
  max_concurrent: [1, 32, 1],
  batch_size: [1, 30, 1],
  max_batch_chars: [1000, 8000, 500],
  max_refine: [0, 2, 1],
  budget_usd: [1, 1000, 1],
} as const satisfies Partial<Record<keyof TranslationDefaults, readonly [number, number, number]>>;

/** The settings a new job takes its translation options from. */
export type Tuning = Pick<Settings, 'translation' | 'compact_short_batches'>;

function skipsDefaultMods({ skip_mods }: TranslationDefaults): boolean {
  return skip_mods.length === translationDefaults.skip_mods.length && translationDefaults.skip_mods.every(id => skip_mods.includes(id));
}

export function isDefaultTuning({ translation, compact_short_batches }: Tuning): boolean {
  return compact_short_batches === compactDefault
    && (Object.keys(translationDefaults) as (keyof TranslationDefaults)[])
      .every(key => key === 'skip_mods' ? skipsDefaultMods(translation) : translation[key] === translationDefaults[key]);
}
