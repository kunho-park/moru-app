import { expect, test } from 'bun:test';
import { fallbacksFor } from './roleChains';

test('a reopened setup keeps only the fallbacks its new models can use', () => {
  const fallbacks = { lead_model: ['openai/gpt-6-luna'], translate_model: ['anthropic/claude-haiku-5-5', 'ollama/gemma3'], terms_model: ['openai/gpt-6-luna'] };
  // A local translation model drops cloud fallbacks; an emptied chat model drops its chain.
  expect(fallbacksFor(fallbacks, { lead_model: '', translate_model: 'ollama/qwen3:8b' })).toEqual({
    translate_model: ['ollama/gemma3'], terms_model: ['openai/gpt-6-luna'],
  });
  // A model never falls back to itself.
  expect(fallbacksFor(fallbacks, { lead_model: 'openai/gpt-6-luna' }).lead_model).toBeUndefined();
  expect(fallbacksFor(fallbacks, { translate_model: 'openai/gpt-6-sol' }).translate_model).toEqual(['anthropic/claude-haiku-5-5']);
});

test('review roles keep the fallbacks on their model side, as every role does', () => {
  const fallbacks = { review_model: ['openai/gpt-6-luna', 'ollama/gemma3'], review_merge_model: ['anthropic/claude-haiku-5-5'] };
  expect(fallbacksFor(fallbacks, { review_model: 'anthropic/claude-haiku-5-5' })).toEqual({
    review_model: ['openai/gpt-6-luna'], review_merge_model: ['anthropic/claude-haiku-5-5'],
  });
  expect(fallbacksFor(fallbacks, { review_merge_model: '' }).review_merge_model).toBeUndefined();
});
