import type { BillingPage, Model } from './ipc';

export const chatgptProvider = 'chatgpt';
export const claudeApiProvider = 'anthropic';
/** The OpenAI-compatible server named in settings. */
export const customProvider = 'custom';

export const localProviders = [
  ['ollama', 'Ollama'], ['lm-studio', 'LM Studio'], ['vllm', 'vLLM'], ['llama.cpp', 'llama.cpp'], ['litellm', 'LiteLLM'],
] as const;

export const publicProviders = [
  ['openai', 'OpenAI'], [claudeApiProvider, 'Claude (Anthropic)'], ['google', 'Google Gemini'], ['deepseek', 'DeepSeek'],
  ['dashscope', 'Qwen (DashScope)'], ['moonshot', 'Moonshot Kimi'], ['zai', 'Zhipu GLM'], ['minimax', 'MiniMax'],
  ['xai', 'xAI'], ['mistral', 'Mistral'], ['groq', 'Groq'], ['cerebras', 'Cerebras'], ['openrouter', 'OpenRouter'],
  ['together', 'Together'], ['fireworks', 'Fireworks'], ['huggingface', 'Hugging Face'],
  ['minimax-cn', 'MiniMax (China)'], ['deepinfra', 'DeepInfra'], ['nvidia', 'NVIDIA'], ['baseten', 'Baseten'], ['novita', 'Novita AI'],
  ['inception', 'Inception'], ['liquid', 'Liquid AI'], ['sambanova', 'SambaNova'], ['stepfun', 'StepFun'], ['venice', 'Venice'],
  ['vercel-ai-gateway', 'Vercel AI Gateway'],
] as const;

export const isLocalProvider = (id: string) => localProviders.some(([provider]) => provider === id);
/** A `provider/model` id served by a runner on this computer. */
export const isLocalModel = (id: string) => isLocalProvider(id.split('/', 1)[0]!);
/** A translate model with a batch endpoint for slow mode: an API key on Anthropic's or OpenAI's own route
 * (`moru_llm::batch::Route`); the app's `anthropic` and `openai` providers are API keys only. */
export const hasBatchRoute = (model: string) => /^(anthropic|openai)\//.test(model);
export const providerNames = new Map<string, string>([[chatgptProvider, 'ChatGPT'], ...localProviders, ...publicProviders, [customProvider, 'Custom']]);

/** Display name of a provider, given its id or a `provider/model` id. */
export function providerName(id: string): string {
  const source = id.split('/', 1)[0] ?? '';
  return providerNames.get(source) ?? source;
}

const billingPages: readonly BillingPage[] = [
  'anthropic_billing', 'deepseek_billing', 'google_billing', 'groq_billing', 'huggingface_billing',
  'openai_billing', 'openrouter_billing', 'together_billing', 'xai_billing', 'zai_billing',
];

/** Where the account behind a `provider/model` id is topped up, when its page is known. */
export function billingPage(id: string): BillingPage | null {
  const page = `${id.split('/', 1)[0]}_billing`;
  return billingPages.find(known => known === page) ?? null;
}

/** The catalog's display name, else the model part of a `provider/model` id. */
export function modelName(id: string, facts?: Pick<Model, 'name'> | null): string {
  const name = facts?.name?.trim();
  if (name) return name;
  const split = id.indexOf('/');
  return split > 0 ? id.slice(split + 1) : id;
}

export function canAssignModel(id: string, chatgptModels: readonly Model[] | null): boolean {
  return !id.startsWith(`${chatgptProvider}/`) || (chatgptModels?.some((model) => model.id === id) ?? false);
}
