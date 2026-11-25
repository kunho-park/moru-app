import { expect, test } from 'bun:test';
import type { LauncherInstance } from './ipc';
import { instanceFolder, matchingPacks, packIntent } from './packIntent';

function pack(id: string, name: string, path: string): LauncherInstance {
  return { id, launcher: 'curseforge', name, path, version: null, minecraft_version: null, loader: null, icon: null };
}

test('translate and list requests read as pack intents', () => {
  expect(packIntent('이 모드팩 번역해')).toEqual({ translate: true, query: '', explicit: true });
  expect(packIntent('ATM10 번역해줘')).toEqual({ translate: true, query: 'ATM10', explicit: false });
  expect(packIntent('ATM10 모드팩 번역해')).toEqual({ translate: true, query: 'ATM10', explicit: true });
  expect(packIntent('/번역')).toEqual({ translate: true, query: '', explicit: true });
  expect(packIntent('/모드팩 atm')).toEqual({ translate: false, query: 'atm', explicit: true });
  expect(packIntent('설치된 모드팩 보여줘')).toEqual({ translate: false, query: '', explicit: true });
  expect(packIntent('오늘 날씨 어때?')).toBeNull();
});

test('instance folders skip a nested game directory', () => {
  expect(instanceFolder('/home/me/curseforge/minecraft/Instances/FTB Evolution Lite')).toBe('FTB Evolution Lite');
  expect(instanceFolder('C:\\PrismLauncher\\instances\\Create Pack\\.minecraft')).toBe('Create Pack');
  expect(instanceFolder('/data/multimc/instances/Old Pack/minecraft/')).toBe('Old Pack');
});

test('a pack answers to its launcher name or its folder, and twins stay a choice', () => {
  const evolution = pack('a', 'FTB Evolution', '/i/FTB Evolution Lite');
  const create = pack('b', 'Create: Above and Beyond', '/prism/instances/CABIN/.minecraft');
  const twins = [pack('c', 'Vault Hunters', '/cf/Vault Hunters'), pack('d', 'Vault Hunters', '/prism/Vault Hunters/.minecraft')];
  const all = [evolution, create, ...twins];
  expect(matchingPacks(all, 'FTB Evolution Lite')).toEqual([evolution]);
  expect(matchingPacks(all, 'ftb evolution')).toEqual([evolution]);
  expect(matchingPacks(all, 'cabin')).toEqual([create]);
  expect(matchingPacks(all, 'above and beyond')).toEqual([create]);
  expect(matchingPacks(all, 'Vault Hunters')).toEqual(twins);
  expect(matchingPacks(all, '  ')).toEqual([]);
});
