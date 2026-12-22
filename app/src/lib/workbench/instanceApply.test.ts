import { expect, test } from 'bun:test';
import { InstanceApplies } from './instanceApply';
import type { Applied, ApplyState, DesktopClient, Withheld } from './ipc';

const applied: Applied = {
  applied_ms: 1, resource_pack: 'All the Mods 10 한글패치 4.2.zip', enabled: true, language: 'ko_kr',
  created: 3, replaced: 1, behind: false, datapack: { place: 'worlds', worlds: 2 },
};
const fresh: ApplyState = {
  blocked: null, instance: 'All the Mods 10', game: 'closed', language: 'en_us', can_enable: true, applied: null, other_job: false,
};

const withheld: Withheld = { rows: [], files: [{ file: 'config/quests/a.snbt', reason: 'access denied', rows: 4 }] };

type Reply = (args: Record<string, unknown>) => unknown;

function harness(replies: Record<string, Reply>) {
  const calls: [string, Record<string, unknown>][] = [];
  const turns: string[] = [];
  const changes: [string, boolean][] = [];
  const client = {
    kind: 'native',
    call: async (command: string, args: Record<string, unknown>) => {
      calls.push([command, args]);
      const reply = replies[command];
      if (!reply) throw new Error(`unexpected ${command}`);
      return reply(args);
    },
  } as unknown as DesktopClient;
  // Apply and undo take the job's turn like the other commands that hold it.
  const applies = new InstanceApplies(client, (id, task) => { turns.push(id); return task(); }, (id, applied) => changes.push([id, applied]));
  return { applies, calls, turns, changes };
}

test('an unknown game waits for the person, and only their answer says it is closed', async () => {
  let state = fresh;
  const { applies, calls, turns, changes } = harness({
    apply_state: () => state,
    apply_to_instance: args => {
      if (!args.gameClosed) return { status: 'unknown' };
      state = { ...fresh, language: 'ko_kr', applied };
      return { status: 'applied', applied, withheld };
    },
    undo_apply: () => {
      state = fresh;
      return { status: 'undone', kept: 0 };
    },
  });
  await applies.load('job');
  expect(applies.get('job').state).toEqual(fresh);
  expect(await applies.apply('job', { language: true })).toEqual({ status: 'unknown' });
  expect(calls.at(-1)).toEqual(['apply_to_instance', { id: 'job', gameClosed: false, language: true }]);
  expect(applies.get('job').ask).toBe('apply');
  // Nothing was applied, so nothing is read back yet.
  expect(calls.filter(([command]) => command === 'apply_state')).toHaveLength(1);

  expect((await applies.apply('job', { language: true, gameClosed: true }))?.status).toBe('applied');
  expect(calls.at(-2)).toEqual(['apply_to_instance', { id: 'job', gameClosed: true, language: true }]);
  expect(calls.at(-1)).toEqual(['apply_state', { id: 'job' }]);
  const entry = applies.get('job');
  expect([entry.ask, entry.busy, entry.error]).toEqual([null, null, null]);
  expect(entry.state?.applied).toEqual(applied);
  expect(turns).toEqual(['job', 'job']);
  // Only the apply that went through changes what the job list shows.
  expect(changes).toEqual([['job', true]]);
  // What it went without stays until the instance changes again.
  expect(entry.withheld).toEqual(withheld);
  await applies.undo('job');
  expect(applies.get('job').withheld).toBeNull();
});

test('a running game is read back, and undo counts what it left', async () => {
  let state: ApplyState = { ...fresh, applied };
  let game: ApplyState['game'] = 'running';
  const { applies, calls, changes } = harness({
    apply_state: () => ({ ...state, game }),
    undo_apply: () => {
      if (game === 'running') return { status: 'running' };
      state = fresh;
      return { status: 'undone', kept: 2 };
    },
  });
  expect(await applies.undo('job')).toEqual({ status: 'running' });
  expect(applies.get('job').state?.game).toBe('running');
  expect(applies.get('job').state?.applied).toEqual(applied);
  game = 'closed';
  await applies.load('job');
  expect(await applies.undo('job')).toEqual({ status: 'undone', kept: 2 });
  expect(calls.filter(([command]) => command === 'undo_apply').map(([, args]) => args.gameClosed)).toEqual([false, false]);
  expect(applies.get('job').kept).toBe(2);
  expect(applies.get('job').state?.applied).toBeNull();
  expect(changes).toEqual([['job', false]]);
});

test('a failure keeps the last state, and a second click while busy does nothing', async () => {
  const pending = Promise.withResolvers<never>();
  const { applies, calls } = harness({
    apply_state: () => fresh,
    apply_to_instance: () => pending.promise,
  });
  await applies.load('job');
  const first = applies.apply('job', { language: false });
  expect(applies.get('job').busy).toBe('apply');
  expect(await applies.apply('job', { language: false })).toBeNull();
  expect(await applies.undo('job')).toBeNull();
  pending.reject(new Error('resourcepacks/pack.zip: Permission denied (os error 13)'));
  expect(await first).toBeNull();
  const entry = applies.get('job');
  expect([entry.busy, entry.error]).toEqual([null, 'resourcepacks/pack.zip: Permission denied (os error 13)']);
  expect(entry.state).toEqual(fresh);
  expect(calls.filter(([command]) => command === 'apply_to_instance')).toHaveLength(1);
});

test('review changes mark an applied translation behind, and a deleted job is forgotten', async () => {
  const { applies } = harness({ apply_state: () => ({ ...fresh, applied }) });
  await applies.load('job');
  applies.reviewed('job');
  expect(applies.get('job').state?.applied?.behind).toBe(true);
  applies.reviewed('other');
  expect(applies.get('other').state).toBeNull();
  applies.forget('job');
  expect(applies.get('job').state).toBeNull();
});
