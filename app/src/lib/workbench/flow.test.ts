import { describe, expect, test } from 'bun:test';
import { progressOf, type StageView } from './flow';
import { JobProgress } from './flowProgress.svelte';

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

  test('reading pictures takes 4 of 100 from translate only in runs that have it', () => {
    const rest = [
      stage('brief', 'todo'), stage('terms', 'todo'), stage('translate', 'todo'),
      stage('review', 'todo'), stage('redo', 'todo'), stage('place', 'todo'), stage('share', 'todo'),
    ];
    const withoutPictures = progressOf([
      stage('brief', 'done'), stage('terms', 'done'), stage('translate', 'done'),
      stage('review', 'todo'), stage('redo', 'todo'), stage('place', 'todo'), stage('share', 'todo'),
    ]);
    const withPicturesDone = progressOf([
      stage('pictures', 'done', 11, 11), ...rest,
    ]);
    const withPicturesHalf = progressOf([
      stage('pictures', 'doing', 5, 10), ...rest,
    ]);
    const withPicturesTranslated = progressOf([
      stage('pictures', 'done', 11, 11), stage('brief', 'done'), stage('terms', 'done'), stage('translate', 'done'),
      stage('review', 'todo'), stage('redo', 'todo'), stage('place', 'todo'), stage('share', 'todo'),
    ]);
    // Pictures alone is 4 of 100; pictures + translate stays equal to translate without pictures (62 of 100 with brief+terms).
    expect(withPicturesDone).toBeCloseTo(0.04, 6);
    expect(withPicturesHalf).toBeCloseTo(0.02, 6);
    expect(withPicturesTranslated).toBeCloseTo(withoutPictures, 6);
  });

  test('tracks unread pictures in the pictures stage when picture batches error', () => {
    const progress = new JobProgress();
    const stages = ['pictures', 'brief', 'terms', 'translate'] as const;
    progress.hear({ event: 'stage', stage: 'pictures', done: 0, total: 11 }, stages);
    progress.hear({ event: 'batch_started', request_id: 1, file: 'level.dat!/pictures', key: 'wall0', entries: 1, stage: 'pictures', samples: [] }, stages);
    progress.hear({ event: 'batch_finished', request_id: 1, status: 'success', reason: null, samples: [] }, stages);
    progress.hear({ event: 'batch_started', request_id: 2, file: 'level.dat!/pictures', key: 'wall1', entries: 1, stage: 'pictures', samples: [] }, stages);
    progress.hear({ event: 'batch_finished', request_id: 2, status: 'error', reason: 'output', samples: [] }, stages);
    progress.hear({ event: 'batch_started', request_id: 3, file: 'level.dat!/pictures', key: 'wall2', entries: 1, stage: 'pictures', samples: [] }, stages);
    progress.hear({ event: 'batch_finished', request_id: 3, status: 'error', reason: 'output', samples: [] }, stages);
    progress.hear({ event: 'batch_started', request_id: 4, file: 'level.dat!/pictures', key: 'wall3', entries: 1, stage: 'pictures', samples: [] }, stages);
    progress.hear({ event: 'batch_finished', request_id: 4, status: 'cancelled', reason: null, samples: [] }, stages);
    progress.hear({ event: 'stage', stage: 'pictures', done: 8, total: 11 }, stages);

    const picStage = progress.views(stages).find(s => s.id === 'pictures');
    expect(picStage).toEqual({ id: 'pictures', state: 'doing', done: 8, total: 11, unread: 2 });
  });
});
