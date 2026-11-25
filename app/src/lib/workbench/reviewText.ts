import type { ReviewChange } from './ipc';
import type { ReviewCopy } from './reviewCopy';

export const blocked = (change: ReviewChange) => change.issues.some(issue => issue.blocking);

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

/** Translate only known persisted validator messages. Unknown provider text stays under details. */
export function diagnostic(message: string, t: ReviewCopy): string | null {
  if (/^(?:missing translation for this key|translation is empty|Translation missing for key:.*)$/.test(message)) return t.missing;
  const term = /^Glossary (?:term|proper noun) mismatch: source has '(.*)' but translation doesn't contain '(.*)'$/.exec(message);
  if (term) return `${t.glossary}: ${term[1]} → ${term[2]}`;
  const length = /^Translation is much (?:longer|shorter) than source \(ratio: ([\d.]+)x\)$/.exec(message);
  if (length) return `${t.length} · ${length[1]}×`;
  const token = /^placeholder (\S+) (dropped|added or duplicated) \((\d+)x\);/.exec(message);
  if (token) return `${t.placeholder} ${token[1]} · ${token[3]}× ${token[2] === 'dropped' ? t.dropped : t.extra}`;
  const fmt = /^(?:Ampersand color code|Color code) count mismatch: source=(\d+), translated=(\d+)$/.exec(message);
  if (fmt) return `${t.codes} · ${fmt[1]} → ${fmt[2]}`;
  const count = /^Placeholder count mismatch for (.+): source=(\d+), translated=(\d+)$/.exec(message);
  return count ? `${t.placeholder} ${count[1]} · ${count[2]} → ${count[3]}` : null;
}
