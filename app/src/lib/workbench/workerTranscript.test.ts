import { expect, test } from 'bun:test';
import type { JobEvent } from './ipc';
import { createWorkerTranscript, recentRequestLimit } from './workerTranscript';

type Start = Extract<JobEvent, { event: 'batch_started' }>;
type Finish = Extract<JobEvent, { event: 'batch_finished' }>;
const key = 'item.shared.name';
const start = (request_id: number, file = 'assets/a/lang/en_us.json'): Start => ({
  event: 'batch_started', request_id, file, key, entries: 1, stage: 'translate', samples: [{ key, source: 'Stone' }],
});
const finish = (request_id: number, translated = '돌'): Finish => ({
  event: 'batch_finished', request_id, status: 'success', reason: null, samples: [{ key, translated, errors: [] }],
});

test('reply belongs to the actual request across files, overlapping keys and refinement calls', () => {
  const book = createWorkerTranscript();
  book.accept(start(11), 10);
  book.accept(start(12, 'assets/b/lang/en_us.json'), 12);
  book.accept({ ...start(13), stage: 'refine' }, 15);
  book.accept(finish(12, '석재'), 20);
  book.accept(finish(13, '바위'), 21);
  expect(book.rows.map(row => [row.task.request_id, row.task.file, row.task.stage, row.reply?.samples[0]?.translated, row.ended])).toEqual([
    [11, 'assets/a/lang/en_us.json', 'translate', undefined, null],
    [12, 'assets/b/lang/en_us.json', 'translate', '석재', 20],
    [13, 'assets/a/lang/en_us.json', 'refine', '바위', 21],
  ]);
  expect(book.active).toBe(1);
});

test('unmatched or repeated events cannot create replies or overwrite a settled request', () => {
  const book = createWorkerTranscript();
  book.accept(finish(2), 1);
  book.accept(start(1), 2);
  book.accept(start(1, 'wrong.json'), 3);
  book.accept({ ...finish(1), status: 'error', reason: 'quota', samples: [] }, 4);
  book.accept(finish(1), 5);
  expect(book.rows).toHaveLength(1);
  expect(book.rows[0]).toMatchObject({ started: 2, ended: 4, status: 'error', task: { file: 'assets/a/lang/en_us.json' }, reply: { reason: 'quota', samples: [] } });
  expect(book.active).toBe(0);
});

test('pause, cancel and interrupted runs only close unfinished requests; a new invocation may reuse an id', () => {
  for (const stop of ['paused', 'cancelled', 'interrupted'] as const) {
    const book = createWorkerTranscript();
    book.accept(start(0), 1);
    book.accept(start(1), 2);
    book.accept({ ...finish(1), status: 'cancelled', samples: [] }, 3);
    book.end(stop, 4);
    expect(book.rows[0]).toMatchObject({ status: stop, reply: null, ended: 4 });
    expect(book.rows[1]).toMatchObject({ status: 'cancelled', ended: 3, reply: { samples: [] } });
    expect(book.active).toBe(0);
    const resumed = createWorkerTranscript();
    resumed.accept(start(0), 5);
    expect(resumed.rows[0]).toMatchObject({ status: 'active', started: 5, reply: null });
  }
});

test('partial replies preserve missing translations and validation details even when clipped keys collide', () => {
  const book = createWorkerTranscript();
  const clipped = 'some.long.key…';
  book.accept({ ...start(6), entries: 12, samples: [{ key: clipped, source: 'First…' }, { key: clipped, source: 'Second' }] }, 1);
  const reply: Finish = { ...finish(6), status: 'partial', reason: 'validation', samples: [
    { key: clipped, translated: '첫째…', errors: [] }, { key: clipped, translated: null, errors: ['Missing translation'] },
  ] };
  book.accept(reply, 2);
  expect(book.rows[0]?.task.entries).toBe(12);
  expect(book.rows[0]?.reply?.samples).toEqual(reply.samples);
  expect(book.rows[0]?.status).toBe('partial');
});

test('retention keeps all in-flight work, a selected older reply, and only the latest settled requests', () => {
  const book = createWorkerTranscript();
  book.accept(start(0), 0); // still awaiting its reply
  book.accept(start(1), 1);
  book.select(1);
  book.accept(finish(1), 2);
  for (let id = 2; id <= recentRequestLimit + 4; id++) {
    book.accept(start(id), id * 2);
    book.accept(finish(id), id * 2 + 1);
  }
  expect(book.rows.length).toBe(recentRequestLimit + 2);
  expect(book.rows.slice(0, 2).map(row => row.task.request_id)).toEqual([0, 1]);
  expect(book.active).toBe(1);
  expect(book.omitted).toBe(3);
  book.select(1);
  expect(book.selected).toBeNull();
  expect(book.omitted).toBe(4);
  expect(book.rows.length).toBe(recentRequestLimit + 1);
  book.end('interrupted', 100);
  expect(book.rows.length).toBe(recentRequestLimit);
  // The oldest-started request just ended; its outcome must actually be visible.
  expect(book.rows[0]).toMatchObject({ task: { request_id: 0 }, status: 'interrupted', ended: 100 });
});
