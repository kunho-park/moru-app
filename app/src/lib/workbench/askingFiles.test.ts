import { expect, test } from 'bun:test';
import type { TermMessage } from './ipc';
import { askingFiles } from './termDesk';

const quest = 'assets/ftbquests/lang/en_us.json';
const create = 'assets/create/lang/en_us.json';

function question(id: number, request_id: number, file: string, term: string): TermMessage {
  return { id, at_ms: id, from: { kind: 'lane', request_id, file }, to: { kind: 'terms' }, kind: 'question', term, rows: 1, ledger: 0 };
}
function answer(id: number, request_id: number, term: string): TermMessage {
  return { id, at_ms: id, from: { kind: 'terms' }, to: { kind: 'lane', request_id }, kind: 'answer', term, decided: '블레이즈 막대', rows: 1, ledger: 1 };
}

test('a file asks while a question from its lane waits for an answer', () => {
  expect(askingFiles([])).toEqual(new Set());
  const asked = [question(1, 4, quest, 'Blaze Rod'), question(2, 7, create, 'Brass Casing')];
  expect(askingFiles(asked)).toEqual(new Set([quest, create]));
  // The answer settles every question with its term, so that file stops asking.
  expect(askingFiles([...asked, answer(3, 4, 'Blaze Rod')])).toEqual(new Set([create]));
  // A later question about the same term asks again until a later answer.
  expect(askingFiles([...asked, answer(3, 4, 'Blaze Rod'), question(4, 9, quest, 'Blaze Rod')])).toEqual(new Set([quest, create]));
  // The checker's questions belong to no lane.
  const checker: TermMessage = { ...question(5, 0, quest, 'Sky Stone'), from: { kind: 'checker' } };
  expect(askingFiles([checker])).toEqual(new Set());
});
