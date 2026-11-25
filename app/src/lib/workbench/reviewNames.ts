import type { ReviewRow, RowId } from './ipc';

export type NameRow = Pick<ReviewRow, 'id' | 'source_text' | 'translated_text' | 'status'>;
export type NameVariant = { head: string; rows: number };
/** A row's translated head as a span, so an edit leaves every other byte alone. */
export type NameMember = { id: RowId; text: string; head: string; start: number; end: number };
/** A source label head, such as `Better Blockz` in `Better Blockz: Luxe Gold`, rendered more than one way. */
export type NameGroup = { key: string; source: string; variants: NameVariant[]; members: NameMember[] };

const separator = /: |：/u;
// Swapping a head must never drop a placeholder, a format code or a line break.
const unsafe = /[\p{Cc}%{}§$\\:：]|&[0-9a-fk-or]/iu;

function labelHead(text: string) {
  // Heads are short; long quest texts need no full scan.
  const found = separator.exec(text.slice(0, 96));
  if (!found) return null;
  const raw = text.slice(0, found.index), trimmed = raw.trim();
  if (!trimmed || unsafe.test(trimmed)) return null;
  const start = raw.length - raw.trimStart().length;
  return { head: trimmed, start, end: start + trimmed.length, chars: [...trimmed].length, words: trimmed.split(/\s+/u).length };
}

/** Label heads the job rendered more than one way, the most widespread name first. */
export function nameGroups(rows: Iterable<NameRow>): NameGroup[] {
  const found = new Map<string, { source: string; variants: Map<string, number>; members: NameMember[] }>();
  for (const row of rows) {
    const text = row.translated_text;
    // Skipped rows keep their source text on purpose.
    if (text === null || row.status === 'skipped' || row.status === 'pending') continue;
    const source = labelHead(row.source_text);
    if (!source || source.start || !/^[\p{Lu}\p{N}]/u.test(source.head) || source.chars < 2 || source.chars > 40 || source.words > 4) continue;
    // A much longer head is a sentence that happens to contain a colon, not a rendering of the label.
    const target = labelHead(text);
    if (!target || target.chars > 40 || target.words > 6) continue;
    const key = source.head.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, '');
    let group = found.get(key);
    if (!group) found.set(key, group = { source: source.head, variants: new Map(), members: [] });
    group.variants.set(target.head, (group.variants.get(target.head) ?? 0) + 1);
    group.members.push({ id: row.id, text, head: target.head, start: target.start, end: target.end });
  }
  const groups: NameGroup[] = [];
  for (const [key, { source, variants, members }] of found) {
    if (variants.size < 2) continue;
    // Sorting is stable, so equal counts keep first-seen order.
    groups.push({ key, source, members, variants: [...variants].map(([head, rows]) => ({ head, rows })).sort((a, b) => b.rows - a.rows) });
  }
  return groups.sort((a, b) => b.members.length - a.members.length);
}

/** Review edits that give every other row of the group this head. */
export function unifyEdits(group: NameGroup, head: string): { id: RowId; text: string }[] {
  return group.members.flatMap(m => m.head === head ? [] : [{ id: m.id, text: m.text.slice(0, m.start) + head + m.text.slice(m.end) }]);
}
