import type { Model } from './ipc';

export const chatgptProvider = 'chatgpt';
export const claudeApiProvider = 'anthropic';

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

export function canAssignModel(id: string, chatgptModels: readonly Model[] | null): boolean {
  return !id.startsWith(`${chatgptProvider}/`) || (chatgptModels?.some((model) => model.id === id) ?? false);
}
