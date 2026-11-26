import { expect, test } from 'bun:test';
import type { DesktopClient } from './ipc';
import { SetupCatalog } from './setupCatalog.svelte';

Object.assign(globalThis, { window: Object.assign(globalThis.window ?? {}, { setTimeout, clearTimeout }) });

test('a saved key shows as saved on every setup step, a refused one does not', async () => {
  const client = {
    kind: 'native',
    call: async (command: string, args: { provider: string }) => {
      if (command !== 'set_provider_key') throw new Error(`unexpected ${command}`);
      if (args.provider === 'openai') throw new Error('Could not update the OS keychain.');
      return null;
    },
  } as unknown as DesktopClient;
  const catalog = new SetupCatalog(client);
  expect(catalog.keys.has('anthropic')).toBe(false);
  expect(await catalog.saveKey('anthropic', 'sk-ant-fixture-key')).toBe('saved');
  expect(catalog.keys.has('anthropic')).toBe(true);
  expect(await catalog.saveKey('openai', 'sk-fixture-key')).toBe('error');
  expect(catalog.keys.has('openai')).toBe(false);
  catalog.close();
});
