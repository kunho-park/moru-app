import type { Locale, Settings, TranslationDefaults } from './ipc';
import { settingsCopy } from './settingsCopy';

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

/** Short facts for what a new job would do differently from the defaults, in settings order. */
export function tuningFacts({ translation: t, compact_short_batches }: Tuning, locale: Locale, number: (value: number) => string): string[] {
  const copy = settingsCopy[locale];
  const d = translationDefaults;
  const facts: string[] = [];
  if (t.max_concurrent !== d.max_concurrent) facts.push(copy.concurrencyFact.replace('{n}', t.max_concurrent == null ? copy.auto : number(t.max_concurrent)));
  if (t.batch_size !== d.batch_size) facts.push(copy.linesFact.replace('{n}', number(t.batch_size)));
  if (t.max_batch_chars !== d.max_batch_chars) facts.push(copy.charsFact.replace('{n}', number(t.max_batch_chars)));
  if (t.max_refine !== d.max_refine) facts.push(copy.repairsFact.replace('{n}', number(t.max_refine)));
  if (t.speech_level !== d.speech_level) facts.push(copy.speechFact.replace('{value}', copy[t.speech_level]));
  if (t.term_style !== d.term_style) facts.push(copy.termsFact.replace('{value}', copy[t.term_style]));
  if (t.budget_usd != null) facts.push(copy.budgetFact.replace('{n}', number(t.budget_usd)));
  const off = (label: string) => facts.push(copy.offFact.replace('{label}', label));
  if (t.use_graph !== d.use_graph) off(copy.namesFirst);
  if (t.no_tm !== d.no_tm) off(copy.memory);
  if (t.curate_terms !== d.curate_terms) off(copy.curateTerms);
  if (t.term_questions !== d.term_questions) off(copy.termQuestions);
  if (t.reuse_previous !== d.reuse_previous) off(copy.reusePrevious);
  if (compact_short_batches !== compactDefault) off(copy.compact);
  if (!skipsDefaultMods(t)) facts.push(copy.skipModsFact.replace('{n}', number(t.skip_mods.length)));
  if (t.auto_resume !== d.auto_resume) off(copy.autoResume);
  return facts;
}
