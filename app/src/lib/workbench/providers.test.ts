import { expect, test } from 'bun:test';
import { billingPage, canAssignModel } from './providers';

const catalog = [{ id: 'chatgpt/listed-model', name: 'Listed model' }];

test('ChatGPT role assignments require the exact ID in the authorized catalog', () => {
  expect(canAssignModel('chatgpt/listed-model', null)).toBe(false);
  expect(canAssignModel('chatgpt/listed-model', [])).toBe(false);
  expect(canAssignModel('chatgpt/unlisted-model', catalog)).toBe(false);
  expect(canAssignModel('chatgpt/listed-model', catalog)).toBe(true);
});

test('an API account has a page to top it up, a plan and a local model none', () => {
  expect(billingPage('anthropic/claude-haiku-5-5')).toBe('anthropic_billing');
  expect(billingPage('openrouter/anthropic/claude-sonnet-5-5')).toBe('openrouter_billing');
  expect(['chatgpt/gpt-5.5', 'ollama/qwen3:8b', 'custom/model', ''].map(billingPage)).toEqual([null, null, null, null]);
});

test('local and API roles do not depend on ChatGPT connection', () => {
  expect(canAssignModel('ollama/installed-model', null)).toBe(true);
  expect(canAssignModel('anthropic/api-model', null)).toBe(true);
  expect(canAssignModel('openai/api-model', null)).toBe(true);
  expect(canAssignModel('', null)).toBe(true);
});
