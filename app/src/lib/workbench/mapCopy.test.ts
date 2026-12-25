import { expect, test } from 'bun:test';
import type { MapInfo } from './ipc';
import { mapCause, mapList, mapReason, mapSources, mapStayItems, mapStayKinds, mapStayLine, unreadableChunks } from './mapCopy';

const map: MapInfo = {
  name: 'Old Castle', release: '1.20.1', regions: 3, chunks: 90,
  sources: { signs: 2, functions: 40, book_pages: 2, new_kind: 7 },
  unreadable: { compressions: { 127: 3, 130: 1 }, damaged_chunks: 2, files: ['datapacks/a.zip'] },
  left: [],
};

test('a list of rows is named by what holds it and where', () => {
  expect(mapList('level.dat!/names', 'ko')).toBe('이름');
  expect(mapList('level.dat!/signs/the_nether', 'ko')).toBe('표지판 · 네더');
  expect(mapList('level.dat!/commands/castle_cellar', 'en')).toBe('Command blocks · castle_cellar');
  // A pack called like its namespace is said once.
  expect(mapList('level.dat!/functions/quest/quest', 'ja')).toBe('関数 · quest');
  expect(mapList('level.dat!/functions/extra/quest', 'zh-CN')).toBe('函数 · extra · quest');
  expect(mapList('level.dat!/pictures', 'ko')).toBe('그림');
  expect(mapList('level.dat!/pictures', 'en')).toBe('Pictures');
  expect(mapList('level.dat!/languages', 'ko')).toBe('언어 파일');
  expect(mapList('level.dat!/languages', 'en')).toBe('Language files');
  expect(mapList('resources.zip!/assets/quest/lang/en_us.json', 'ko')).toBeNull();
  expect(mapList('mods/quest.jar!/assets/quest/lang/en_us.json', 'ko')).toBeNull();
});

test('counts read from the most common source, unknown ones by their own name', () => {
  expect(mapSources(map, 'en')).toEqual([
    { label: 'Functions', count: 40 }, { label: 'new_kind', count: 7 },
    { label: 'Signs', count: 2 }, { label: 'Book pages', count: 2 },
  ]);
  expect(unreadableChunks(map)).toBe(6);
});

test('a map error says its cause in the person’s language, any other stays raw', () => {
  expect(mapCause('world-several: There is more than one world here. Choose one: A, B', 'ko')).toStartWith('월드가 여러 개');
  expect(mapCause('world-open: /saves/A/session.lock: denied', 'en')).toStartWith('Minecraft has this world open');
  expect(mapCause('map-pack-invalid: no pack.mcmeta', 'ko')).toContain('pack.mcmeta');
  expect(mapCause('map-pack-gone: missing', 'en')).toStartWith('The chosen resource pack could not be found');
  expect(mapCause('map-pack-large: 2GB', 'ja')).toContain('リソースパック');
  expect(mapCause('world-new: something else', 'ko')).toBeNull();
  expect(mapCause('The folder moved or was replaced.', 'ko')).toBeNull();
  expect(mapReason('texture', 'zh-CN')).toBe('资源包使用此名称');
});

test('untranslated stays sort largest first, format Korean books with 쪽, and cap long lists', () => {
  const stays = { signs: 41, books: 12, commands: 87 };
  expect(mapStayLine(stays, 'ko')).toBe('명령 87 · 표지판 41 · 책 12쪽');
  expect(mapStayLine(stays, 'en')).toBe('Commands 87 · Signs 41 · Books 12');
  expect(mapStayKinds({ signs: 41, books: 12 }, 'ko')).toBe('표지판·책');
  expect(mapStayKinds({ signs: 41, books: 12 }, 'en')).toBe('Signs & Books');

  const many = { functions: 233, signs: 55, pictures: 31, names: 17, displays: 16, books: 3, commands: 2, level: 1 };
  expect(mapStayItems(many, 'ko')).toHaveLength(8);
  expect(mapStayLine(many, 'ko', 4)).toBe('함수 233 · 표지판 55 · 그림 31 · 이름 17 외 22줄');
  expect(mapStayLine(many, 'en', 4)).toBe('Functions 233 · Signs 55 · Pictures 31 · Names 17 +22 more');
});
