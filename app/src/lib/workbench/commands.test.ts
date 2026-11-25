import { expect, test } from 'bun:test';
import { actions, commandDetail, matchCommands, resolveCommand, type Command } from './commands';

const all = actions.map(([id]) => id);
const settled: Command[] = ['translate', 'folder', 'review', 'export', 'publish', 'models', 'settings', 'account'];

test('a partial name with one match runs it on Enter', () => {
  expect(matchCommands('/검', all)).toEqual(['review']);
  expect(resolveCommand('/검', all)).toBe('review');
  expect(resolveCommand('/rev', all)).toBe('review');
  expect(resolveCommand('/Rev', all)).toBe('review');
});

test('several matches need a choice; nothing matches is unknown', () => {
  expect(matchCommands('/모', all)).toEqual(['packs', 'models']);
  expect(resolveCommand('/모', all)).toBeNull();
  expect(resolveCommand('/없음', all)).toBeNull();
  expect(matchCommands('/검수 지금', all)).toEqual([]);
});

test('the menu lists only commands that can apply now, an exact name first', () => {
  expect(matchCommands('/', settled)).toEqual(settled);
  expect(matchCommands('/일', settled)).toEqual([]);
  expect(matchCommands('/일', [...settled, 'pause'])).toEqual(['pause']);
  expect(matchCommands('/log', all)).toEqual(['logs']);
  expect(matchCommands('/로그', all)).toEqual(['logs', 'account']);
  expect(resolveCommand('/로그', all)).toBe('logs');
});

test('an exact name still resolves when the command is not available', () => {
  expect(resolveCommand('/일시정지', settled)).toBe('pause');
  expect(resolveCommand('  /pause ', settled)).toBe('pause');
});

test('descriptions never repeat the command name', () => {
  expect(commandDetail('검수', '검수')).toBeNull();
  expect(commandDetail('번역', '번역 시작')).toBeNull();
  expect(commandDetail('logs', 'Log')).toBeNull();
  expect(commandDetail('pictures', '이미지 번역 · 베타')).toBe('이미지 번역 · 베타');
  expect(commandDetail('이미지', '이미지 번역 · 베타')).toBeNull();
  expect(commandDetail('로그인', '디스코드')).toBe('디스코드');
  expect(commandDetail('확인', '모드팩 확인')).toBe('모드팩 확인');
});
