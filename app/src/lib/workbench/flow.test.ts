import { describe, expect, test } from 'bun:test';
import { progressOf, type StageView } from './flow';

const stage = (id: StageView['id'], state: StageView['state'], done = 0, total = 0): StageView => ({ id, state, done, total });

describe('how far a job is', () => {
  test('counts to the end only once it is shared', () => {
    const translated = [stage('translate', 'done'), stage('review', 'done'), stage('place', 'done'), stage('share', 'doing', 0, 1)];
    expect(progressOf(translated)).toBeLessThan(1);
    expect(progressOf([...translated.slice(0, 3), stage('share', 'done', 1, 1)])).toBe(1);
  });

  test('moves with what was counted, and not without it', () => {
    const at = (done: number, total: number) => progressOf([stage('brief', 'done'), stage('translate', 'doing', done, total), stage('review', 'todo')]);
    expect(at(0, 0)).toBe(at(0, 100));
    expect(at(50, 100)).toBeGreaterThan(at(49, 100));
    // A count that ran over its total takes nothing from the parts after it.
    expect(at(120, 100)).toBe(at(100, 100));
    expect(progressOf([])).toBe(0);
  });
});
