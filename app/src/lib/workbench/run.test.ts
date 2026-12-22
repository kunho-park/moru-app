import { expect, test } from 'bun:test';
import { plugin } from 'bun';
import { compileModule } from 'svelte/compiler';
import type { DesktopClient, Job } from './ipc';

// Compile runes modules (`*.svelte.ts`) so the real run state runs here.
plugin({
  name: 'svelte-runes',
  setup(build) {
    build.onLoad({ filter: /\.svelte\.ts$/ }, async ({ path }) => {
      const source = new Bun.Transpiler({ loader: 'ts' }).transformSync(await Bun.file(path).text());
      return { contents: compileModule(source, { filename: path, generate: 'client' }).js.code, loader: 'js' };
    });
  },
});
// Dynamic: the compile plugin above must be registered before the module loads.
const { JobRun } = await import('./run.svelte');

test('ceiling changes go out in order and a refused one puts back the last accepted value', async () => {
  const run = new JobRun();
  run.accept({ event: 'job', job: { id: 'job', max_concurrent: 15 } as Job, control_id: 'job:token' });
  expect(run.ceiling).toBe(15);
  const sent: number[] = [];
  const refusal = Promise.withResolvers<null>();
  const client = {
    kind: 'native',
    call: (_command: string, { limit }: { limit: number }) => {
      sent.push(limit);
      return limit === 3 ? refusal.promise : Promise.resolve(null);
    },
  } as unknown as DesktopClient;

  await run.setCeiling(client, 8);
  const refused = run.setCeiling(client, 3);
  expect(run.ceiling).toBe(3);
  refusal.reject(new Error('This run is no longer accepting controls.'));
  await refused;
  expect(sent).toEqual([8, 3]);
  expect(run.ceiling).toBe(8);
  expect(run.ceilingError).toBe('This run is no longer accepting controls.');

  run.finish();
  await run.setCeiling(client, 4);
  expect(sent).toEqual([8, 3]);
});

test('a rate limit shows the slower pace until the run is back at its own', () => {
  const run = new JobRun();
  run.accept({ event: 'job', job: { id: 'job', max_concurrent: 8 } as Job, control_id: 'job:token' });
  const logged = run.log.length;
  run.accept({ event: 'throttled', until_ms: 1_000, at_once: 4 });
  expect(run.throttle).toEqual({ until: 1_000, atOnce: 4 });
  run.accept({ event: 'throttled', until_ms: null, at_once: 4 });
  expect(run.throttle).toEqual({ until: null, atOnce: 4 });
  run.accept({ event: 'throttled', until_ms: null, at_once: 8 });
  expect(run.throttle).toBeNull();
  expect(run.log.length).toBe(logged);

  run.accept({ event: 'throttled', until_ms: 2_000, at_once: 2 });
  run.finish();
  expect(run.throttle).toBeNull();
});

test('a run waiting for budget room says so until its calls go out or it ends', () => {
  const run = new JobRun();
  run.accept({ event: 'job', job: { id: 'job', max_concurrent: 15 } as Job, control_id: 'job:token' });
  run.accept({ event: 'plan', total: 40, settled: 0 });
  const logged = run.log.length;
  run.accept({ event: 'budget_wait', waiting: true });
  expect(run.budgetWait).toBe(true);
  run.accept({ event: 'budget_wait', waiting: false });
  expect(run.budgetWait).toBe(false);
  // A state, not news: the log keeps neither edge.
  expect(run.log.length).toBe(logged);

  run.accept({ event: 'budget_wait', waiting: true });
  run.finish();
  expect(run.budgetWait).toBe(false);
});
