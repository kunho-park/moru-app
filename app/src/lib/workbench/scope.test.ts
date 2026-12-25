import { expect, test } from 'bun:test';
import type { Scope, ScopeUnit } from './ipc';
import { findUnits, kindRows, leavesOut, leftOut, MAP_PICTURES_FILE, mapWayOf, pickKind, pickPictures, pickUnit, pickWay, picturesLeftOut, unitName, unitRows } from './scope';

const create: ScopeUnit = {
  ids: ['create', 'flywheel'], root: 'mods/create-6.0.jar!/', name: 'Create',
  files: [
    { path: 'assets/create/lang/en_us.json', kind: 'language', lines: 900, existing: 100 },
    { path: 'assets/create/patchouli_books/guide/en_us/entries/cog.json', kind: 'books', lines: 40, existing: 0 },
  ],
  existing: [{ from: 'shipped', lines: 100 }],
};
const jade: ScopeUnit = {
  ids: ['jade'], root: 'mods/Jade.jar!/', name: null,
  files: [{ path: 'assets/jade/lang/en_us.json', kind: 'language', lines: 5, existing: 60 }], existing: [],
};
const config: ScopeUnit = {
  ids: [], root: 'config/', name: null, existing: [],
  files: [
    { path: 'ftbquests/quests/lang/en_us.snbt', kind: 'quests', lines: 300, existing: 0 },
    { path: 'fancymenu/title.txt', kind: 'menus', lines: 7, existing: 0 },
  ],
};
const paxi: ScopeUnit = {
  ids: [], root: 'config/paxi/datapacks/Extra.zip!/', name: null, existing: [],
  files: [{ path: 'data/extra/advancement/root.json', kind: 'data', lines: 2, existing: 0 }],
};
const units = [jade, config, create, paxi];
const sent = (scope: Scope) => units.flatMap(unit => unit.files.filter(file => !leavesOut(scope, unit, file)).map(file => file.path));

test('mods, places and kinds are listed with what goes, the most first', () => {
  const scope: Scope = { mods: ['jade'], kinds: ['books'] };
  expect(unitRows(units, scope).map(row => [unitName(row.unit, 'en'), row.lines, row.sent, row.existing, row.out])).toEqual([
    ['Create', 940, 900, 100, 'part'], ['config', 307, 307, 0, 'none'], ['jade', 5, 0, 60, 'all'], ['Extra.zip', 2, 2, 0, 'none'],
  ]);
  expect(kindRows(units, scope).map(row => [row.kind, row.lines, row.out])).toEqual([
    ['language', 905, 'part'], ['quests', 300, 'none'], ['books', 40, 'all'], ['menus', 7, 'none'], ['data', 2, 'none'],
  ]);
  expect(leftOut(units, scope)).toEqual({ files: 2, lines: 45 });
});

test('a mod is left out by its id, so an update of its jar stays out, and comes back whole', () => {
  const out = pickUnit(units, {}, create, true);
  expect(out).toEqual({ mods: ['create'] });
  const updated = { ...create, root: 'mods/create-6.1.jar!/' };
  expect(updated.files.every(file => leavesOut(out, updated, file))).toBe(true);
  expect(pickUnit(units, out, create, false)).toEqual({});
  // Whichever of its ids it was left out by.
  expect(pickUnit(units, { mods: ['flywheel', 'jade'] }, create, false)).toEqual({ mods: ['jade'] });
});

test('a place left out takes what lies below it along, and gives back only what is asked for', () => {
  const out = pickUnit(units, {}, config, true);
  expect(out).toEqual({ files: ['config/'] });
  expect(sent(out)).toEqual([...jade.files, ...create.files].map(file => file.path));
  const back = pickUnit(units, out, paxi, false);
  expect(sent(back)).toEqual([...jade.files, ...create.files, ...paxi.files].map(file => file.path));
});

test('a kind left out holds a mod out until the kind is back', () => {
  const scope = pickKind({}, 'language', true);
  const row = unitRows(units, scope).find(({ unit }) => unit === jade)!;
  expect([row.out, row.held]).toEqual(['all', true]);
  expect(sent(pickUnit(units, scope, jade, false))).not.toContain('assets/jade/lang/en_us.json');
  expect(pickKind(scope, 'language', false)).toEqual({});
  expect(unitRows(units, pickUnit(units, scope, jade, true)).find(({ unit }) => unit === jade)!.held).toBe(false);
});

test('mods are found by id, name or folder, however they are typed', () => {
  const { found, unknown } = findUnits(units, ['Create', 'JADE', 'config', 'Twilight Forest', ''], 'en');
  expect(found).toEqual([create, jade, config]);
  expect(unknown).toEqual(['Twilight Forest', '']);
});

test('a map is left out list by list, each called what holds its rows', () => {
  const signs: ScopeUnit = {
    ids: [], root: 'level.dat!/signs/', name: null, existing: [],
    files: [
      { path: 'overworld', kind: 'world', lines: 300, existing: 0 }, { path: 'the_nether', kind: 'world', lines: 12, existing: 0 },
    ],
  };
  const names: ScopeUnit = {
    ids: [], root: 'level.dat!/names', name: null, existing: [], files: [{ path: '', kind: 'world', lines: 40, existing: 0 }],
  };
  const map = [signs, names];
  expect(unitRows(map, {}).map(row => unitName(row.unit, 'ko'))).toEqual(['표지판', '이름']);
  expect(findUnits(map, ['표지판', 'level.dat!/names'], 'ko').found).toEqual(map);
  expect(pickUnit(map, {}, signs, true)).toEqual({ files: ['level.dat!/signs/'] });
  const out = pickUnit(map, {}, names, true);
  expect(out).toEqual({ files: ['level.dat!/names'] });
  expect(leftOut(map, out)).toEqual({ files: 1, lines: 40 });
});

test('pictures of a map or modpack can be left out and put back through scope.kinds', () => {
  expect(picturesLeftOut({})).toBe(false);
  const out = pickPictures({}, true);
  expect(out).toEqual({ kinds: ['pictures'] });
  expect(picturesLeftOut(out)).toBe(true);
  expect(pickPictures(out, false)).toEqual({});
  // Other excluded kinds and files stay intact when toggling pictures.
  const kept = pickPictures({ kinds: ['books'], files: ['level.dat!/names'] }, true);
  expect(kept).toEqual({ kinds: ['books', 'pictures'], files: ['level.dat!/names'] });
  expect(pickPictures(kept, false)).toEqual({ kinds: ['books'], files: ['level.dat!/names'] });
});

test('a map translation way toggles cleanly and survives kind or picture edits', () => {
  expect(mapWayOf({})).toBe('copy');
  expect(mapWayOf({ way: 'pack' })).toBe('pack');
  const packScope = pickWay({ kinds: ['pictures'] }, 'pack');
  expect(packScope).toEqual({ kinds: ['pictures'], way: 'pack' });
  expect(pickPictures(packScope, false)).toEqual({ way: 'pack' });
  expect(pickKind({ way: 'pack' }, 'books', true)).toEqual({ kinds: ['books'], way: 'pack' });
  expect(pickWay(packScope, 'copy')).toEqual({ kinds: ['pictures'] });
});
