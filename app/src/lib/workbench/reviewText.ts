import type { ReviewChange, ReviewRow } from './ipc';
import type { ReviewCopy } from './reviewCopy';

export const blocked = (change: ReviewChange) => change.issues.some(issue => issue.blocking);
/** A change's messages, the ones that block it first. */
export const changeMessages = (change: ReviewChange) =>
  change.issues.toSorted((a, b) => Number(b.blocking) - Number(a.blocking)).map(issue => issue.message);

/** Same non-overlapping, case-sensitive literal semantics as Rust str::replace. */
export function occurrences(text: string, find: string): number {
  if (!find) return 0;
  let count = 0;
  for (let offset = 0;;) {
    const i = text.indexOf(find, offset);
    if (i < 0) return count;
    count++;
    offset = i + find.length;
  }
}

/** Preserve a shared prefix and suffix; don't split surrogate pairs in a highlight. */
export function changedSpan(before: string, after: string) {
  const a = Array.from(before), b = Array.from(after);
  let start = 0, tail = 0;
  while (start < a.length && start < b.length && a[start] === b[start]) start++;
  while (tail < a.length - start && tail < b.length - start && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  return { prefix: a.slice(0, start).join(''), before: a.slice(start, a.length - tail).join(''), after: b.slice(start, b.length - tail).join(''), suffix: a.slice(a.length - tail).join('') };
}

// moru-core `placeholder.rs`, in its overlap-priority order. Rust's \w, \s and \d are Unicode classes.
const space = String.raw`\p{White_Space}`;
const tag = String.raw`[A-Za-z][\p{Alphabetic}\p{M}\p{Nd}\p{Pc}\p{Join_Control}:.\-]*`;
type Kind = 'COLOR' | 'RESET' | 'ARG' | 'VAR' | 'TAG' | 'BR';
const patterns: [name: string, regex: RegExp, kind: (literal: string) => Kind][] = [
  ['patchouli_macro', /\/\$|\$\([^)]*\)/gu, literal => literal === '/$' ? 'RESET' : patchouli(literal.slice(2, -1))],
  ['js_template', /\$\{[^{}]*\}/gu, () => 'VAR'],
  ['java_format', /%(?:\p{Nd}+\$)?[sdfxXobeEgGaAcChHn%]/gu, () => 'ARG'],
  // (?i) also folds k with the Kelvin sign.
  ['mc_color_section', /§[0-9a-fk-orA-FK-OR\u212A]/gu, color],
  ['mc_color_ampersand', /&[0-9a-fk-orA-FK-OR\u212A]/gu, color],
  ['named_placeholder', /\{[^}]+\}/gu, () => 'VAR'],
  ['xml_tags', new RegExp(`<[^>${space}]+>|<${tag}(?:[${space}]+${tag}[${space}]*=[${space}]*(?:"[^"]*"|'[^']*'|[^${space}>]+))+[${space}]*/?>|<${tag}[${space}]*/>`, 'gu'), () => 'TAG'],
  ['special_chars', /\\[nrt]/gu, () => 'BR'],
];

// `/$` closes what a `$(…)` opened; without one, "$5/$10" is a price.
const found = (name: string, regex: RegExp, text: string) =>
  name === 'patchouli_macro' && !text.includes('$(') ? [] : [...text.matchAll(regex)];

function color(literal: string): Kind {
  return literal[1]?.toLowerCase() === 'r' ? 'RESET' : 'COLOR';
}

function patchouli(body: string): Kind {
  if (['', 'reset', 'clear', 'nocolor'].includes(body)) return 'RESET';
  if (/^(?:br2?|2br|p|li\p{Nd}?)$/u.test(body)) return 'BR';
  if (['/l', '/t', '/c'].includes(body)) return 'TAG';
  const colon = body.indexOf(':');
  if (colon > 0) return body.slice(0, colon) === 'k' ? 'VAR' : 'TAG';
  return body === 'playername' ? 'VAR' : 'COLOR';
}

/** What `placeholder::protect` protects in `text`, in order: earlier patterns win overlaps. */
function protectedSpans(text: string) {
  const spans: { start: number; literal: string; kind: Kind }[] = [];
  const claimed: [number, number][] = [];
  for (const [name, regex, kind] of patterns) {
    for (const match of found(name, regex, text)) {
      const start = match.index, end = start + match[0].length;
      if (claimed.some(([from, to]) => start < to && from < end)) continue;
      claimed.push([start, end]);
      spans.push({ start, literal: match[0], kind: kind(match[0]) });
    }
  }
  return spans.sort((a, b) => a.start - b.start);
}

/** `text` split around its protected literals: odd indices are literals. */
export function placeholderParts(text: string): string[] {
  const parts: string[] = [];
  let at = 0;
  for (const { start, literal } of protectedSpans(text)) {
    parts.push(text.slice(at, start), literal);
    at = start + literal.length;
  }
  parts.push(text.slice(at));
  return parts;
}

/** Each token `placeholder::protect` gives `source`, with the literal it stands for. */
export function placeholderTokens(source: string): Map<string, string> {
  const spans = protectedSpans(source);
  // A kind is numbered only when it has two or more distinct literals.
  const distinct = new Map<Kind, string[]>();
  for (const { literal, kind } of spans) {
    const seen = distinct.get(kind);
    if (!seen) distinct.set(kind, [literal]);
    else if (!seen.includes(literal)) seen.push(literal);
  }
  const tokens = new Map<string, string>();
  for (const { literal, kind } of spans) {
    const seen = distinct.get(kind)!;
    tokens.set(seen.length === 1 ? `{{${kind}}}` : `{{${kind}${seen.indexOf(literal) + 1}}}`, literal);
  }
  return tokens;
}

const token = /\{\{[A-Z]+\d*\}\}/g;

/** A failed answer can keep the model's protected tokens: show and edit the source's literals instead. */
export function shownText(row: Pick<ReviewRow, 'status' | 'source_text' | 'translated_text'>): string | null {
  const text = row.translated_text;
  if (row.status !== 'failed' || !text?.includes('{{')) return text;
  const tokens = placeholderTokens(row.source_text);
  return text.replace(token, found => tokens.get(found) ?? found);
}

/** Distinct literals one validator pattern counts in the source. */
function literals(source: string, name: string): string[] {
  const regex = patterns.find(([pattern]) => pattern === name)?.[1];
  return regex ? [...new Set(found(name, regex, source).map(match => match[0]))] : [];
}

const counted = (label: string, shown: string[], from: string, to: string) => `${[label, ...shown].join(' ')} · ${from} → ${to}`;

const refusedMarkup = /^markup (.+) (dropped|added or duplicated) \((\d+)x\);/;

/** Why a line is open, or was not taken: `marks` are placeholders, codes and tags, `place` where a map keeps it. */
export type OpenReason =
  | 'no_answer' | 'limit' | 'credit' | 'account' | 'unchanged' | 'name' | 'length' | 'lines' | 'marks' | 'place' | 'source_changed' | 'other';
type Rule = [RegExp, OpenReason, (match: RegExpExecArray, t: ReviewCopy, source: string) => string];
const rules: Rule[] = [
  [/^(?:missing translation for this key|translation is empty|Translation is empty|Translation missing for key:.*)$/, 'no_answer', (_, t) => t.missing],
  [/^Translation appears unchanged from source$/, 'unchanged', (_, t) => t.sameAsSource],
  [/^Glossary (?:term|proper noun) mismatch: source has '(.*)' but translation doesn't contain '(.*)'$/, 'name', (m, t) => `${t.glossary}: ${m[1]} → ${m[2]}`],
  [/^Translation is much (?:longer|shorter) than source \(ratio: ([\d.]+)x\)$/, 'length', (m, t) => `${t.length} · ${m[1]}×`],
  [/^placeholder (\S+) (dropped|added or duplicated) \((\d+)x\);/, 'marks', (m, t, source) =>
    `${t.placeholder} ${placeholderTokens(source).get(m[1]!) ?? m[1]} · ${m[3]}× ${m[2] === 'dropped' ? t.dropped : t.extra}`],
  [/^(Ampersand color code|Color code) count mismatch: source=(\d+), translated=(\d+)$/, 'marks', (m, t, source) =>
    counted(t.codes, literals(source, m[1] === 'Color code' ? 'mc_color_section' : 'mc_color_ampersand'), m[2]!, m[3]!)],
  // Colour codes are counted twice natively; the same line lets the duplicate fold away.
  [/^Placeholder count mismatch for (\w+): source=(\d+), translated=(\d+)$/, 'marks', (m, t, source) =>
    counted(m[1]!.startsWith('mc_color') ? t.codes : t.placeholder, literals(source, m[1]!), m[2]!, m[3]!)],
  [/^Extra \w+ placeholders in translation$/, 'marks', (_, t) => `${t.placeholder} · ${t.extra}`],
  [/^Numbered placeholder order changed$/, 'marks', (_, t) => `${t.placeholder} · ${t.order}`],
  [/^Unrestored placeholder tokens found: (.+)$/, 'marks', (m, t, source) => {
    const tokens = placeholderTokens(source);
    return `${t.placeholder} ${m[1]!.split(', ').map(found => tokens.has(found) ? `${found} → ${tokens.get(found)}` : found).join(', ')}`;
  }],
  [/^(?:Keep the source placeholder values and unnumbered argument order$|The model changed protected placeholders$|Placeholder validation failed for original text: )/, 'marks', (_, t) => `${t.placeholder} · ${t.differs}`],
  [/^(?:no usable model answer|no translation returned|The model did not return a translation for this key|No review answer for this row\.)$/, 'no_answer', (_, t) => t.noAnswer],
  [/^(?:provider unavailable after retries$|Model request unavailable: )/, 'no_answer', (_, t) => t.unavailable],
  [/^Model quota exhausted: /, 'limit', (_, t) => t.quota],
  [/^Model credit exhausted: /, 'credit', (_, t) => t.credit],
  [/^Model account refused: /, 'account', (_, t) => t.account],
  [/^(?:Model response could not be read: |Invalid AI review response: |The review response was incomplete |The model returned (?:an unselected|a duplicate) review row\.$)/, 'no_answer', (_, t) => t.unreadable],
  [/^Model request was cancelled$/, 'no_answer', (_, t) => t.stopped],
  [/^(?:Retranslation|AI review) timed out\./, 'no_answer', (_, t) => t.timedOut],
  [/^The source is a literal with no text to translate$/, 'unchanged', (_, t) => t.literal],
  [/^Another operation is still using this job or session\.$/, 'no_answer', (_, t) => t.busyJob],
  [/^This row's text is too large for one AI review request/, 'length', (_, t) => t.tooLarge],
  [/: the row changed after preview; generate a new preview$/, 'source_changed', (_, t) => t.stale],
  [/: the source row is missing or has changed$|^the source text changed after the translation$/, 'source_changed', (_, t) => t.sourceChanged],
  [/^No failed or warning rows are left for AI review\.$/, 'other', (_, t) => t.noIssues],
  // What the writer of the row's file refuses, as moru-core's `structured/rules.rs` says it.
  [refusedMarkup, 'marks', (m, t) => `${t.markup} ${m[1]} · ${m[3]}× ${m[2] === 'dropped' ? t.dropped : t.extra}`],
  [/^text is too long here \((\d+), at most (\d+)\); shorten it$/, 'length', (m, t) => `${t.tooLong} · ${m[1]} / ${m[2]}`],
  [/^text reads as code here; it must stay plain text$/, 'marks', (_, t) => t.readsAsCode],
  [/^text breaks the line; it must stay on one line$/, 'lines', (_, t) => t.oneLine],
  // What a translated copy of a map can't take, as moru-core's `world/text.rs` says it.
  [/^text is too long for a sign \(/, 'length', (_, t) => t.mapSign],
  [/^text is too long for a hanging sign \(/, 'length', (_, t) => t.mapHangingSign],
  [/^text is too long for a book page \(/, 'length', (_, t) => t.mapPage],
  [/^text must keep its (\d+) lines, blank ones included$/, 'lines', (m, t) => t.mapLines.replace('{n}', m[1]!)],
  [/^the styled pieces changed order;/, 'marks', (_, t) => t.mapOrder],
  [/^every tag and value of the source must be there exactly once,/, 'marks', (_, t) => t.mapMarks],
  [/^the name of a function or a file changed /, 'marks', (_, t) => t.mapId],
  [/^a picture letter of the map's font \(/, 'marks', (_, t) => t.mapPicture],
  [/^there are words beside a value where the source has none;/, 'marks', (_, t) => t.mapPlace],
  [/^a piece that can be clicked is empty;/, 'marks', (_, t) => t.mapEvent],
  [/^target selectors \(@p, @a\) changed;/, 'marks', (_, t) => t.mapSelector],
  [/^another name in this map has the same translation,/, 'name', (_, t) => t.mapSameName],
  [/^text can't be written in every place its source stands in$/, 'place', (_, t) => t.mapUnwritable],
  // Quality flaws from moru-core/src/quality.rs and validator.rs.
  [/^Translated another way elsewhere: '(.*)'$/, 'name', (m, t) => `${t.flawUneven}: ${m[1]}`],
  [/^Left untranslated: '(.*)'$/, 'unchanged', (m, t) => `${t.flawUntranslated}: ${m[1]}`],
  [/^Written in another language: '(.*)'$/, 'other', (m, t) => `${t.flawScript}: ${m[1]}`],
  [/^Missing or changed value: '(.*)'$/, 'marks', (m, t) => `${t.flawValue}: ${m[1]}`],
  [/^Much shorter than its source: something is left out$/, 'other', (_, t) => t.flawShort],
  [/^Much longer than its source: something is added$/, 'length', (_, t) => t.flawLong],
  [/^'(.*)' is there twice and once in the source(?:: what this line says in colour is '(.*)')?$/, 'other', (m, t) =>
    m[2] ? `${t.flawRepeated}: ${m[1]} (${m[2]})` : `${t.flawRepeated}: ${m[1]}`],
  [/^Changes its tone within one text: (.+)$/, 'other', (m, t) => `${t.flawRegister}: ${m[1]}`],
  [/^Wrong particle: '(.*)'$/, 'other', (m, t) => `${t.flawGrammar}: ${m[1]}`],
  [/^The game cannot read '(.*)'$/, 'marks', (m, t) => `${t.unreadableFormat}: ${m[1]}`],
  [/^Extra key in translation: (.+)$/, 'marks', (m, t) => `${t.extraKey}: ${m[1]}`],
];

/** Translate known native messages; `source` maps protected tokens back to its literals. Unknown provider text stays under details. */
export function diagnostic(message: string, t: ReviewCopy, source = ''): string | null {
  for (const [pattern, , line] of rules) {
    const match = pattern.exec(message);
    if (match) return line(match, t, source);
  }
  return null;
}

/** Why a reviewer corrected a line, unless that only repeats the `kind` it already stands under. */
export function fixReason({ category, reason }: { category: string; reason: string | null }, kind: string): string | null {
  const plain = (text: string) => text.replace(/[\p{P}\p{Z}]+/gu, ' ').trim().toLowerCase();
  return reason && ![kind, category].map(plain).includes(plain(reason)) ? reason : null;
}

/** The reason of a row that stayed open: the first of its messages that says one. */
export function openReason(messages: readonly string[]): OpenReason {
  for (const message of messages) {
    const rule = rules.find(([pattern]) => pattern.test(message));
    if (rule) return rule[1];
  }
  return 'other';
}

/** Localized, deduplicated lines for one row's messages, or `fallback` when none is known. */
export function issueLines(messages: readonly string[], t: ReviewCopy, source: string, fallback: string): string[] {
  // The restorer's catch-all repeats what a token count already says, and a
  // count repeats the literals the file's writer named.
  const specific = messages.some(m => /^placeholder \S+ (?:dropped|added or duplicated) /.test(m));
  const named = new Set(messages.flatMap(m => refusedMarkup.exec(m)?.[1] ?? []));
  const repeats = (message: string) => {
    const pattern = /^Placeholder count mismatch for (\w+):/.exec(message)?.[1] ??
      (message.startsWith('Color code count mismatch:') ? 'mc_color_section' : null);
    return pattern !== null && literals(source, pattern).some(literal => named.has(literal));
  };
  const lines = new Set<string>();
  for (const message of messages) {
    if (specific && message.startsWith('Placeholder validation failed for original text: ')) continue;
    if (named.size && (repeats(message) || message.startsWith('Extra '))) continue;
    const line = diagnostic(message, t, source);
    if (line) lines.add(line);
  }
  return lines.size ? [...lines] : [fallback];
}
