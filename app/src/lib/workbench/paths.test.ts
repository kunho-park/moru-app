import { expect, test } from 'bun:test';
import { shownPath } from './ipc';

test.each([
  [String.raw`\\?\C:\Users\Player\모드팩`, String.raw`C:\Users\Player\모드팩`],
  [String.raw`\\?\UNC\server\share\pack`, String.raw`\\server\share\pack`],
  [String.raw`\\?\unc\server\share`, String.raw`\\server\share`],
  [String.raw`C:\Users\Player\pack`, String.raw`C:\Users\Player\pack`],
  [String.raw`\\server\share\pack`, String.raw`\\server\share\pack`],
  [String.raw`\\.\device`, String.raw`\\.\device`],
  ['/home/player/packs/모드팩', '/home/player/packs/모드팩'],
  ['kubejs/assets/moru/lang/en_us.json', 'kubejs/assets/moru/lang/en_us.json'],
  ['', ''],
])('shownPath(%j) is %j', (path, expected) => {
  const identity = path;
  expect(shownPath(path)).toBe(expected);
  expect(path).toBe(identity);
});
