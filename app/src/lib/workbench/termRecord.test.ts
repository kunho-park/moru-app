import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, TermMessage } from './ipc';

// Compile runes modules (`*.svelte.ts`) so the real run and record run here.
plugin({
  name: 'svelte-runes',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
// Dynamic: the compile plugin above must be registered before the modules load.
const { JobRun } = await import('./run.svelte');
const { TermRecord } = await import('./termRecord.svelte');

const file = 'config/alpha/lang/en_us.json';
const ask = (id: number, term: string, request_id = 1): TermMessage => ({
  id, at_ms: id, from: { kind: 'lane', request_id, file }, to: { kind: 'terms' }, kind: 'question', reason: 'duplicate',
  term, renderings: ['오스뮴', '오스뮴 광석'], rows: 2, ledger: 1,
});
const answer = (id: number, term: string, request_id = 1): TermMessage => ({
  id, at_ms: id, from: { kind: 'terms' }, to: { kind: 'lane', request_id }, kind: 'answer', term, decided: '오스뮴', rows: 2, ledger: 2,
});
function client(reply: () => Promise<TermMessage[]>) {
  const calls: unknown[] = [];
  const fake = {
    kind: 'native',
    call: (command: string, args: unknown) => {
      if (command !== 'job_term_messages') return Promise.reject(new Error(`unexpected ${command}`));
      calls.push(args);
      return reply();
    },
  } as unknown as DesktopClient;
  return { fake, calls };
}

test('a run keeps its term messages, and the diagnostic log stays metadata', () => {
  const run = new JobRun();
  run.accept({ event: 'term_message', message: ask(7, 'Osmium') });
  run.accept({ event: 'plan', total: 10, settled: 0 });
  run.accept({ event: 'term_message', message: answer(8, 'Osmium') });
  expect(run.terms.map(message => message.id)).toEqual([7, 8]);
  expect(run.termsFrom).toBe(7);
  expect(run.log.map(entry => entry.message.event)).toEqual(['plan']);
});

test('the saved record and the live run read as one conversation; only the live run waits', async () => {
  const { fake, calls } = client(async () => [ask(1, 'Brass Casing'), ask(2, 'Coke'), answer(3, 'Coke')]);
  const run = new JobRun();
  run.accept({ event: 'term_message', message: ask(4, 'Osmium', 2) });
  const record = new TermRecord(fake, 'job', run);
  await record.load();
  expect(calls).toEqual([{ id: 'job' }]);
  expect(record.state).toBe('ready');
  expect(record.messages.map(message => message.id)).toEqual([1, 2, 3, 4]);
  expect(record.live).toBe(true);
  expect(record.waiting.map(message => message.id)).toEqual([4]);
  expect(record.unanswered).toBe(1);

  run.accept({ event: 'term_message', message: answer(5, 'Osmium', 2) });
  expect(record.waiting).toEqual([]);
  run.accept({ event: 'term_message', message: ask(6, 'Mana Pool', 3) });
  run.finish();
  expect(record.live).toBe(false);
  expect(record.waiting).toEqual([]);
  expect(record.unanswered).toBe(2);
});

test('a failed read keeps what the run heard and says why', async () => {
  const { fake } = client(() => Promise.reject(new Error('unknown command job_term_messages')));
  const run = new JobRun();
  run.accept({ event: 'term_message', message: ask(1, 'Osmium') });
  const record = new TermRecord(fake, 'job', run);
  await record.load();
  expect(record.state).toBe('error');
  expect(record.problem).toBe('unknown command job_term_messages');
  expect(record.messages.map(message => message.id)).toEqual([1]);
});

test('a draft without a job asks nothing of the desktop', async () => {
  const { fake, calls } = client(async () => []);
  const record = new TermRecord(fake, null, null);
  await record.load();
  expect(calls).toEqual([]);
  expect([record.state, record.live, record.messages]).toEqual(['idle', false, []]);
});
