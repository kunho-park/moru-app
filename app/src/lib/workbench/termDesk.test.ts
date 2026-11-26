import { expect, test } from 'bun:test';
import type { TermMessage } from './ipc';
import { termCopy } from './termCopy';
import { askingLanes, candidatesByTerm, candidateTargets, mergeTerms, proposalLine, questionTerms, recentTurns, recipient, speaker, termLimit, termThread } from './termDesk';

const file = 'mods/Mekanism-1.21.1-10.7.7.64.jar!/assets/mekanism/lang/en_us.json';
const other = 'config/ftbquests/quests/chapters/ores.snbt';
const lane = (request_id: number, path = file) => ({ kind: 'lane' as const, request_id, file: path });
const ask = (id: number, term: string, from: TermMessage['from'] = lane(14), reason: TermMessage['reason'] = 'duplicate'): TermMessage => ({
  id, at_ms: 1_000 * id, from, to: { kind: 'terms' }, kind: 'question', reason, term, renderings: ['오스뮴', '오스뮴 광석'], rows: 12, ledger: 1,
});
const answer = (id: number, term: string, to: TermMessage['to'] = { kind: 'lane', request_id: 14 }, decided: string | null = '오스뮴', ledger = 2): TermMessage => ({
  id, at_ms: 1_000 * id, from: { kind: 'terms' }, to, kind: 'answer', term, decided, rows: 12, ledger,
});
const curated = (id: number, rows: number): TermMessage => ({
  id, at_ms: 1_000 * id, from: { kind: 'terms' }, to: { kind: 'channel' }, kind: 'curated', term: '', rows, ledger: 1,
});
const ids = (messages: readonly TermMessage[]) => messages.map(message => message.id);
const ko = termCopy('ko');

test('the saved record and live events merge by id, oldest first, without repeats', () => {
  const saved = [curated(1, 52), ask(2, 'Osmium'), answer(3, 'Osmium')];
  const live = [answer(3, 'Osmium'), ask(5, 'Ingot'), ask(4, 'Dust')];
  expect(ids(mergeTerms(saved, live))).toEqual([1, 2, 3, 4, 5]);
  expect(ids(mergeTerms([], live))).toEqual([3, 4, 5]);
  expect(ids(mergeTerms(saved, []))).toEqual([1, 2, 3]);
});

test('the merged view keeps the newest messages like terms.jsonl', () => {
  const many = Array.from({ length: termLimit + 5 }, (_, i) => ask(i + 1, `Term ${i}`));
  const merged = mergeTerms(many.slice(0, 100), many.slice(100));
  expect(merged).toHaveLength(termLimit);
  expect(merged[0]?.id).toBe(6);
  expect(merged.at(-1)?.id).toBe(termLimit + 5);
});

test('an answer settles every earlier question with its exact term', () => {
  const thread = termThread([ask(1, 'Osmium'), ask(2, 'Osmium', { kind: 'checker' }), ask(3, 'osmium'), answer(4, 'Osmium')]);
  expect(thread.answers.get(1)?.id).toBe(4);
  expect(thread.answers.get(2)?.id).toBe(4);
  expect(ids(thread.open)).toEqual([3]);
  expect([thread.questions, thread.replies]).toEqual([3, 1]);
});

test('a later violation of a decided term waits for a later answer', () => {
  const settled = [ask(1, 'Osmium'), answer(2, 'Osmium'), ask(3, 'Osmium', lane(20), 'violation')];
  expect(ids(termThread(settled).open)).toEqual([3]);
  expect(termThread(settled).answers.get(3)).toBeUndefined();
  const again = termThread([...settled, answer(4, 'Osmium', { kind: 'lane', request_id: 20 }, '오스뮴', 3)]);
  expect(again.open).toEqual([]);
  expect(again.answers.get(1)?.id).toBe(2);
  expect(again.answers.get(3)?.id).toBe(4);
  expect(again.ledger).toBe(3);
});

test('an answer that comes before a question never settles it', () => {
  expect(ids(termThread([answer(1, 'Osmium'), ask(2, 'Osmium')]).open)).toEqual([2]);
});

test('only lanes with an open question are asking; the checker is not a lane', () => {
  const messages = [ask(1, 'Osmium', lane(14)), ask(2, 'Ingot', lane(15)), ask(3, 'Dust', { kind: 'checker' }), answer(4, 'Ingot', { kind: 'lane', request_id: 15 })];
  expect([...askingLanes(messages)]).toEqual([14]);
  expect(askingLanes([...messages, answer(5, 'Osmium')]).size).toBe(0);
});

test('consecutive messages of one kind from one speaker form one turn', () => {
  const thread = termThread([
    curated(1, 52),
    ask(2, 'Osmium', lane(14)), ask(3, 'Ingot', lane(14)),
    ask(4, 'Dust', lane(15)),
    ask(5, 'Dust', lane(15, other)),
    ask(6, 'Gear', { kind: 'checker' }), ask(7, 'Plate', { kind: 'checker' }),
    answer(8, 'Osmium'), answer(9, 'Dust', { kind: 'lane', request_id: 15 }), answer(10, 'Gear', { kind: 'channel' }),
    curated(11, 3),
  ]);
  expect(thread.turns.map(turn => [turn.key, turn.kind, ids(turn.messages)])).toEqual([
    [1, 'curated', [1]],
    [2, 'question', [2, 3]],
    [4, 'question', [4]],
    [5, 'question', [5]],
    [6, 'question', [6, 7]],
    [8, 'answer', [8, 9, 10]],
    [11, 'curated', [11]],
  ]);
  expect(thread.turns[1]?.at).toBe(2_000);
});

test('the newest turns fill the page and the rest are counted', () => {
  const thread = termThread([curated(1, 5), ask(2, 'A'), ask(3, 'B'), ask(4, 'C', lane(15)), answer(5, 'A'), answer(6, 'B')]);
  expect(recentTurns(thread.turns, 2)).toEqual({ shown: thread.turns.slice(3), hidden: 4 });
  expect(recentTurns(thread.turns, 3)).toEqual({ shown: thread.turns.slice(2), hidden: 3 });
  expect(recentTurns(thread.turns, 50)).toEqual({ shown: thread.turns, hidden: 0 });
  expect(recentTurns([], 50)).toEqual({ shown: [], hidden: 0 });
});

test('speakers and recipients read as lanes a player knows, the checker and the channel', () => {
  const thread = termThread([ask(1, 'Osmium', lane(1400)), answer(2, 'Osmium', { kind: 'lane', request_id: 1400 }), answer(3, 'Dust', { kind: 'channel' }), answer(4, 'Gear', { kind: 'lane', request_id: 9 })]);
  const [toLane, toChannel, toUnknown] = thread.turns[1]!.messages;
  expect(speaker(lane(1400), ko)).toEqual({ name: 'Mekanism', request: 1400, file });
  expect(speaker({ kind: 'checker' }, ko)).toEqual({ name: '검사', request: null, file: null });
  expect(speaker({ kind: 'terms' }, termCopy('en'))).toEqual({ name: 'Terminologist', request: null, file: null });
  expect(recipient(toLane!, thread, ko)).toEqual({ name: 'Mekanism', request: 1400, file });
  expect(recipient(toChannel!, thread, ko)).toEqual({ name: '#용어', request: null, file: null });
  expect(recipient(toUnknown!, thread, ko)).toEqual({ name: '', request: 9, file: null });
});

test('an answer goes back to the lane that used its request id last', () => {
  const thread = termThread([ask(1, 'Osmium', lane(3, other)), ask(2, 'Dust', lane(3)), answer(3, 'Dust', { kind: 'lane', request_id: 3 })]);
  expect(thread.lanes.get(3)).toBe(file);
});

test('every language labels the conversation, and counts fill in', () => {
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    const text = termCopy(locale);
    expect(Object.values(text).every(label => label.trim().length > 0)).toBe(true);
    for (const label of [text.ledger, text.rows, text.curated]) expect(label).toContain('{n}');
  }
  expect(ko.ledger.replace('{n}', '3')).toBe('장부 3판');
  expect(termCopy('en').curated.replace('{n}', '52')).toBe('Settled 52 terms');
});

test('each question term is asked about once, newest first', () => {
  const messages = [ask(1, 'Osmium'), answer(2, 'Osmium'), ask(3, 'osmium '), ask(4, 'Steel Casing'), curated(5, 3), ask(6, ' ')];
  expect(questionTerms(messages)).toEqual(['Steel Casing', 'osmium ']);
});

test("moru.gg's contested candidates show as one line per term", () => {
  const groups = candidatesByTerm([
    { term: 'Osmium ', key_scope: ['item.*'], candidates: [{ target: '오스뮴', contributors: 3 }, { target: '오스미움', contributors: 2 }] },
    { term: 'osmium', key_scope: [], candidates: [{ target: '오스미움', contributors: 1 }, { target: '삼투', contributors: 1 }] },
  ]);
  expect([...groups.keys()]).toEqual(['osmium']);
  expect(candidateTargets(groups.get('osmium'))).toEqual(['오스뮴', '오스미움', '삼투']);
  expect(candidateTargets(groups.get('steel casing'))).toEqual([]);
  expect(ko.candidates.replace('{n}', '2')).toBe('moru.gg 후보 2개');
});

test("a finished job's proposal line", () => {
  const number = (n: number) => String(n);
  expect(proposalLine(null, ko, number)).toBeNull();
  expect(proposalLine({ sent: 0, accepted: 0, waiting: 0 }, ko, number)).toBeNull();
  expect(proposalLine({ sent: 12, accepted: 10, waiting: 0 }, ko, number)).toBe('용어 제안 12개 · 받아들임 10');
  expect(proposalLine({ sent: 0, accepted: 0, waiting: 12 }, ko, number)).toBe('용어 제안 12개 · 보내기 대기');
  expect(proposalLine({ sent: 12, accepted: 10, waiting: 1 }, ko, number)).toBe('용어 제안 12개 · 받아들임 10 · 대기 1');
  for (const locale of ['ko', 'en', 'ja', 'zh-CN'] as const) {
    const text = termCopy(locale);
    for (const label of [text.candidates, text.proposals, text.accepted, text.toSendCount]) expect(label).toContain('{n}');
  }
});
