import { expect, test } from 'bun:test';
import { loaderLabel, packFacts } from './launcherCopy';

test('loader ids read as the loader name and its own version', () => {
  expect(loaderLabel('neoforge-21.1.172')).toBe('NeoForge 21.1.172');
  expect(loaderLabel('forge-47.2.0')).toBe('Forge 47.2.0');
  expect(loaderLabel('fabric-0.15.11-1.20.1', '1.20.1')).toBe('Fabric 0.15.11');
  expect(loaderLabel('fabric-loader-0.15.11-1.20.1')).toBe('Fabric 0.15.11');
  expect(loaderLabel('quilt_loader 0.26.4')).toBe('Quilt 0.26.4');
  expect(loaderLabel('1.20.1-forge-47.2.0')).toBe('Forge 47.2.0');
  expect(loaderLabel('forge-1.20.1-47.2.0', '1.20.1')).toBe('Forge 47.2.0');
  expect(loaderLabel('Forge')).toBe('Forge');
});

test('formatted, unknown and missing loaders', () => {
  expect(loaderLabel('NeoForge 21.1.172')).toBe('NeoForge 21.1.172');
  expect(loaderLabel('liteloader-1.12.2')).toBe('liteloader-1.12.2');
  expect(loaderLabel('constructor-1.0')).toBe('constructor-1.0');
  expect(loaderLabel(null)).toBeNull();
  expect(loaderLabel('  ')).toBeNull();
});

test('pack facts list version, loader and game version that exist', () => {
  expect(packFacts({ version: '1.4.0', loader: 'neoforge-21.1.172', minecraft_version: '1.21.1' })).toBe('1.4.0 · NeoForge 21.1.172 · MC 1.21.1');
  expect(packFacts({ version: null, loader: 'fabric-0.15.11-1.20.1', minecraft_version: '1.20.1' })).toBe('Fabric 0.15.11 · MC 1.20.1');
  expect(packFacts({ version: '2.0', loader: null, minecraft_version: null })).toBe('2.0');
  expect(packFacts({ version: null, loader: null, minecraft_version: null })).toBe('');
  expect(packFacts(null)).toBe('');
});
