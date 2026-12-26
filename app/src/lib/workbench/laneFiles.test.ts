import { expect, test } from 'bun:test';
import { laneName, modName } from './laneFiles.svelte';

test('jar members are named after the mod, without versions or loaders', () => {
  expect(laneName('mods/Mekanism-1.21.1-10.7.7.64.jar!/assets/mekanism/lang/en_us.json')).toBe('Mekanism');
  expect(laneName('mods/sophisticatedbackpacks-1.21.1-3.23.4.1188.jar!/assets/sophisticatedbackpacks/lang/en_us.json')).toBe('sophisticatedbackpacks');
  expect(laneName('mods/appliedenergistics2-19.2.10.jar!/assets/ae2/lang/en_us.json')).toBe('appliedenergistics2');
  expect(laneName('mods\\Jade-1.20.1-forge-11.6.1.jar!\\assets\\jade\\lang\\en_us.json')).toBe('Jade');
  expect(laneName('mods/create-1.21.1-6.0.4.jar!/META-INF/jarjar/flywheel-neoforge-1.0.0.jar!/assets/flywheel/lang/en_us.json')).toBe('flywheel');
  expect(laneName('mods/botania-1.20.1-443.jar!/assets/botania/patchouli_books/lexicon/en_us/entries/intro.json')).toBe('botania · Patchouli');
  expect(laneName('mods/appliedenergistics2-19.2.10.jar!/assets/ae2/ae2guide/ae2-mechanics/channels.md')).toBe('appliedenergistics2 · GuideME');
  expect(laneName('mods/Modern-Industrialization-2.5.14.jar!/assets/modern_industrialization/mi_guidebook/index.md')).toBe('Modern-Industrialization · GuideME');
  expect(laneName('mods/oritech-neoforge-1.21.1-1.2.14.jar!/assets/oracle_index/books/oritech/content/machines/pulverizer.mdx')).toBe('oritech · Oracle Index');
});

test('loose files are named after the folder that holds lang/', () => {
  expect(laneName('config/collapsiblegroups/lang/en_us.json')).toBe('collapsiblegroups');
  expect(laneName('kubejs/assets/kubejs/lang/en_us.json')).toBe('kubejs');
  expect(laneName('config/somemod/en_us.json')).toBe('somemod');
  expect(laneName('resourcepacks/Better Leaves/assets/minecraft/lang/en_us.json')).toBe('Better Leaves');
});

test('quests, books and scripts keep their kind, never a bare locale file', () => {
  expect(laneName('config/ftbquests/quests/lang/en_us.snbt')).toBe('FTB Quests');
  expect(laneName('config/ftbquests/quests/lang/en_us/chapters/void_invasion.snbt')).toBe('FTB Quests · void_invasion');
  expect(laneName('config/ftbquests/quests/chapters/getting_started.snbt')).toBe('FTB Quests · getting_started');
  expect(laneName('patchouli_books/guide/en_us/entries/basics.json')).toBe('Patchouli · guide');
  expect(laneName('kubejs/startup_scripts/items.js')).toBe('KubeJS · items');
  expect(laneName('en_us.json')).toBe('en_us.json');
});

test('mod names follow the scanner', () => {
  expect(modName('Jade-1.20.1-forge-11.6.1.jar')).toBe('Jade');
  expect(modName('journeymap_neoforge_v6.0.jar')).toBe('journeymap');
  expect(modName('1.20.1-only.jar')).toBe('1.20.1-only');
});
