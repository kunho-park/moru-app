import { expect, test } from 'bun:test';
import type { AiConnection, Model } from './ipc';
import { billingPage, canAssignModel, modelFirst, pictureReaderFor, readableModelName, recommendedFirst, recommendedFor, roleUse } from './providers';

test('an account’s role assignments require the exact ID in its own list', () => {
  for (const plan of ['chatgpt', 'openai-codex', 'claude-code']) {
    const listed = [{ id: `${plan}/listed-model`, name: 'Listed model' }];
    expect(canAssignModel(`${plan}/listed-model`, null)).toBe(false);
    expect(canAssignModel(`${plan}/listed-model`, [])).toBe(false);
    expect(canAssignModel(`${plan}/unlisted-model`, listed)).toBe(false);
    expect(canAssignModel(`${plan}/listed-model`, listed)).toBe(true);
  }
});

test('an API account has a page to top it up, a plan and a local model none', () => {
  expect(billingPage('anthropic/claude-haiku-5-5')).toBe('anthropic_billing');
  expect(billingPage('openrouter/anthropic/claude-sonnet-5-5')).toBe('openrouter_billing');
  // Out of credit, Claude Code was signed in to Anthropic's Console.
  expect(billingPage('claude-code/claude-haiku-5-5')).toBe('anthropic_billing');
  expect(['chatgpt/gpt-5.5', 'ollama/qwen3:8b', 'custom/model', ''].map(billingPage)).toEqual([null, null, null, null]);
});

test('local and API roles do not depend on ChatGPT connection', () => {
  expect(canAssignModel('ollama/installed-model', null)).toBe(true);
  expect(canAssignModel('anthropic/api-model', null)).toBe(true);
  expect(canAssignModel('openai/api-model', null)).toBe(true);
  expect(canAssignModel('', null)).toBe(true);
});

test('the suggested model comes first and the rest keep their order', () => {
  const models: Model[] = [
    { id: 'chatgpt/gpt-6.2-sol', name: 'Sol', recommended: ['long_chat'] },
    { id: 'chatgpt/gpt-6.1-terra', name: 'Terra', recommended: [] },
    { id: 'chatgpt/gpt-6-luna', name: 'Luna', recommended: ['translate_model', 'lead_model'] },
  ];
  const ids = (list: readonly Model[]) => list.map(({ name }) => name);
  expect(recommendedFor(models, 'translate_model')?.name).toBe('Luna');
  expect(ids(recommendedFirst(models, roleUse('lead_model')))).toEqual(['Luna', 'Sol', 'Terra']);
  // No suggestion for the role, or from the provider: nothing moves.
  expect(recommendedFirst(models, roleUse('terms_model'))).toBe(models);
  expect(recommendedFirst(models, roleUse('review_model'))).toBe(models);
});

test('readableModelName formats model slugs into concise names', () => {
  expect(readableModelName('openai-codex/gpt-6-luna')).toBe('GPT-6 Luna');
  expect(readableModelName('openai-codex/gpt-6-sol')).toBe('GPT-6 Sol');
  expect(readableModelName('openrouter/google/gemini-2.5-flash')).toBe('Gemini 2.5 Flash');
  expect(readableModelName('anthropic/claude-sonnet-4-5')).toBe('Claude Sonnet 4.5');
  expect(readableModelName('openai/gpt-6-sol', { name: 'GPT-6 Sol' })).toBe('GPT-6 Sol');
});

test('modelFirst moves a matching model id to the top and leaves absent ids untouched', () => {
  const models: Model[] = [
    { id: 'openrouter/gemini-2.5-flash', name: 'Flash', recommended: ['translate_model'] },
    { id: 'openrouter/google/gemini-2.5-pro', name: 'Pro' },
    { id: 'openrouter/deepseek/deepseek-chat', name: 'DeepSeek' },
  ];
  expect(modelFirst(models, 'openrouter/google/gemini-2.5-pro').map((m) => m.name)).toEqual(['Pro', 'Flash', 'DeepSeek']);
  expect(modelFirst(models, 'openrouter/missing')).toBe(models);
  expect(modelFirst(models, null)).toBe(models);
});

test('pictureReaderFor reads models.pictures for the matching provider', () => {
  const connections: AiConnection[] = [
    {
      provider: 'openrouter', kind: 'key', state: 'ready', account: null, detail: null,
      models: { fast: 'openrouter/gemini-2.5-flash', strong: 'openrouter/google/gemini-2.5-pro', pictures: 'openrouter/google/gemini-2.5-pro' },
    },
    {
      provider: 'ollama', kind: 'local', state: 'ready', account: null, detail: null,
      models: { fast: 'ollama/qwen3:8b', strong: 'ollama/qwen3:32b', pictures: null },
    },
    {
      provider: 'openai-codex', kind: 'plan', state: 'signed_out', account: null, detail: null,
      models: null,
    },
  ];
  expect(pictureReaderFor(connections, 'openrouter')).toBe('openrouter/google/gemini-2.5-pro');
  expect(pictureReaderFor(connections, 'ollama')).toBeNull();
  expect(pictureReaderFor(connections, 'openai-codex')).toBeNull();
  expect(pictureReaderFor(connections, 'anthropic')).toBeNull();
});
