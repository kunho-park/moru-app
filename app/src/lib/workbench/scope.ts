import type { Key } from './copy';
import { basename, type LeftOut, type Locale, type MapWay, type Scope, type ScopeFile, type ScopeUnit, type TextKind } from './ipc';
import { mapList } from './mapCopy';

// What a job leaves out, decided as the app's own `scope.rs` does: by mod, by
// kind of text and by file. Every change here names only what it is about, so
// the rest of the pack, and what an update adds, stays in.

export const MAP_PICTURES_FILE = 'level.dat!/pictures';

export const textKinds: readonly TextKind[] = ['language', 'quests', 'books', 'scripts', 'menus', 'data', 'world', 'pictures'];
export const kindWords = {
  language: 'kindLanguage', quests: 'kindQuests', books: 'kindBooks', scripts: 'kindScripts', menus: 'kindMenus', data: 'kindData',
  world: 'kindWorld', pictures: 'kindPictures',
} as const satisfies Record<TextKind, Key>;

/** How much of a mod, a place or a kind is left out. */
export type Share = 'none' | 'part' | 'all';
/** `lines` a run would translate were nothing left out, `sent` with the choice as it is, `existing` ones already in
 * the target language. */
export type Tally = { out: Share; files: number; lines: number; sent: number; existing: number };
/** `held`: only kinds left out keep it out, so putting the mod itself back changes nothing. */
export type UnitRow = Tally & { unit: ScopeUnit; held: boolean };
export type KindRow = Tally & { kind: TextKind };

const pathOf = (unit: ScopeUnit, file: ScopeFile) => unit.root + file.path;

/** Whether `scope` names the file's mod, or its path. */
function named(scope: Scope, unit: ScopeUnit, file: ScopeFile): boolean {
  const path = pathOf(unit, file);
  return unit.ids.some(id => scope.mods?.includes(id))
    || Boolean(scope.files?.some(entry => entry === path || (entry.endsWith('/') && path.startsWith(entry))));
}

export function leavesOut(scope: Scope, unit: ScopeUnit, file: ScopeFile): boolean {
  return Boolean(scope.kinds?.includes(file.kind)) || named(scope, unit, file);
}

function tally(files: readonly (readonly [ScopeFile, boolean])[]): Tally {
  const sum = { files: files.length, lines: 0, sent: 0, existing: 0 };
  let left = 0;
  for (const [file, out] of files) {
    sum.lines += file.lines;
    sum.existing += file.existing;
    if (out) left++; else sum.sent += file.lines;
  }
  return { ...sum, out: left === 0 ? 'none' : left === files.length ? 'all' : 'part' };
}

/** The pack's mods and places, the most to translate first. */
export function unitRows(units: readonly ScopeUnit[], scope: Scope): UnitRow[] {
  return units.map(unit => {
    const row = tally(unit.files.map(file => [file, leavesOut(scope, unit, file)] as const));
    return { ...row, unit, held: row.out === 'all' && !unit.files.some(file => named(scope, unit, file)) };
  }).sort((a, b) => b.lines - a.lines || b.existing - a.existing);
}

/** The kinds of text the pack has. */
export function kindRows(units: readonly ScopeUnit[], scope: Scope): KindRow[] {
  return textKinds.flatMap(kind => {
    const files = units.flatMap(unit => unit.files.filter(file => file.kind === kind).map(file => [file, leavesOut(scope, unit, file)] as const));
    return files.length ? [{ ...tally(files), kind }] : [];
  });
}

/** What a mod or a place is called: the name it declares, else its id, else its folder or archive; a map's list by
 * what holds its rows. */
export function unitName(unit: ScopeUnit, locale: Locale): string {
  return unit.name ?? unit.ids[0] ?? mapList(unit.root.replace(/\/$/, ''), locale) ?? basename(unit.root.replace(/!?\/$/, ''));
}

/** Files and lines left out, as the app counts them. */
export function leftOut(units: readonly ScopeUnit[], scope: Scope): LeftOut {
  const left = { files: 0, lines: 0 };
  for (const unit of units) for (const file of unit.files) {
    if (!leavesOut(scope, unit, file)) continue;
    left.files++;
    left.lines += file.lines;
  }
  return left;
}

type Sets = { mods: Set<string>; kinds: Set<TextKind>; files: Set<string> };

function edit(scope: Scope, change: (sets: Sets) => void): Scope {
  const sets: Sets = { mods: new Set(scope.mods), kinds: new Set(scope.kinds), files: new Set(scope.files) };
  change(sets);
  return {
    ...sets.mods.size ? { mods: [...sets.mods].sort() } : {},
    ...sets.kinds.size ? { kinds: textKinds.filter(kind => sets.kinds.has(kind)) } : {},
    ...sets.files.size ? { files: [...sets.files].sort() } : {},
    ...scope.way ? { way: scope.way } : {},
  };
}

/** Put `paths` back: an entry for a whole folder that held one of them gives way to the rest of what it held. */
function release(units: readonly ScopeUnit[], files: Set<string>, paths: ReadonlySet<string>): void {
  for (const entry of [...files]) {
    if (!entry.endsWith('/')) {
      if (paths.has(entry)) files.delete(entry);
      continue;
    }
    const held = units.flatMap(unit => unit.files.map(file => pathOf(unit, file))).filter(path => path.startsWith(entry));
    if (!held.some(path => paths.has(path))) continue;
    files.delete(entry);
    for (const path of held) if (!paths.has(path)) files.add(path);
  }
}

/** Leave a whole mod or place out, or put it back; kinds left out stay out. */
export function pickUnit(units: readonly ScopeUnit[], scope: Scope, unit: ScopeUnit, out: boolean): Scope {
  const paths = new Set(unit.files.map(file => pathOf(unit, file)));
  return edit(scope, ({ mods, files }) => {
    if (!out) {
      for (const id of unit.ids) mods.delete(id);
      release(units, files, paths);
      return;
    }
    for (const path of paths) files.delete(path);
    if (unit.ids.length) mods.add(unit.ids[0]!);
    else if (unit.root) files.add(unit.root);
    // Files beside the pack's folders share no path of their own.
    else for (const path of paths) files.add(path);
  });
}

export function pickKind(scope: Scope, kind: TextKind, out: boolean): Scope {
  return edit(scope, ({ kinds }) => { if (out) kinds.add(kind); else kinds.delete(kind); });
}

/** Whether `scope` leaves pictures out (both maps and modpacks). */
export function picturesLeftOut(scope: Scope): boolean {
  return Boolean(scope.kinds?.includes('pictures'));
}

/** Leave pictures out of a job, or put them back. */
export function pickPictures(scope: Scope, out: boolean): Scope {
  return pickKind(scope, 'pictures', out);
}

/** Which way a map scope translates: `pack` (resource pack only) or `copy` (translated copy of the map). */
export function mapWayOf(scope?: Scope | null): MapWay {
  return scope?.way === 'pack' ? 'pack' : 'copy';
}

/** Switch a map's translation way while keeping the rest of `scope` intact. */
export function pickWay(scope: Scope, way: MapWay): Scope {
  const { way: _prev, ...rest } = scope;
  return way === 'pack' ? { ...rest, way: 'pack' } : rest;
}

/** Mods or places a person or the chat model names, by id, by the name shown or by folder; `unknown` ones match nothing. */
export function findUnits(units: readonly ScopeUnit[], names: readonly string[], locale: Locale): { found: ScopeUnit[]; unknown: string[] } {
  const plain = (name: string) => name.toLocaleLowerCase().replace(/[\s_'’-]+/g, '');
  const found = new Set<ScopeUnit>();
  const unknown: string[] = [];
  for (const name of names) {
    const wanted = plain(name);
    const matches = wanted ? units.filter(unit =>
      [...unit.ids, unitName(unit, locale), unit.root, unit.root.replace(/!?\/$/, '')].some(known => plain(known) === wanted)) : [];
    if (matches.length) for (const unit of matches) found.add(unit); else unknown.push(name);
  }
  return { found: [...found], unknown };
}
