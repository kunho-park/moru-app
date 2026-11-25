import { expect, test } from 'bun:test';
import { canAssignModel } from './providers';

const catalog = [{ id: 'chatgpt/listed-model', name: 'Listed model' }];

test('ChatGPT role assignments require the exact ID in the authorized catalog', () => {
  expect(canAssignModel('chatgpt/listed-model', null)).toBe(false);
  expect(canAssignModel('chatgpt/listed-model', [])).toBe(false);
  expect(canAssignModel('chatgpt/unlisted-model', catalog)).toBe(false);
  expect(canAssignModel('chatgpt/listed-model', catalog)).toBe(true);
});

test('local and API roles do not depend on ChatGPT connection', () => {
  expect(canAssignModel('ollama/installed-model', null)).toBe(true);
  expect(canAssignModel('anthropic/api-model', null)).toBe(true);
  expect(canAssignModel('openai/api-model', null)).toBe(true);
  expect(canAssignModel('', null)).toBe(true);
});
