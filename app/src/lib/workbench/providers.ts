import type { AiConnection, BillingPage, Model, ModelRole, ModelUse } from './ipc';

export const chatgptProvider = 'chatgpt';
/** ChatGPT by the sign-in Codex uses. */
export const codexProvider = 'openai-codex';
/** Claude by the Claude Code on this computer. */
export const claudeCodeProvider = 'claude-code';
export const claudeApiProvider = 'anthropic';
/** The OpenAI-compatible server named in settings. */
export const customProvider = 'custom';

/** The sign-ins to a ChatGPT plan, moru's first choice first. */
export const planProviders = [[chatgptProvider, 'ChatGPT'], [codexProvider, 'ChatGPT (Codex)']] as const;
/** Every sign-in in place of an API key. */
export const accountProviders = [...planProviders, [claudeCodeProvider, 'Claude Code']] as const;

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
/** A provider, or a `provider/model` id, on a ChatGPT plan: calls count against the plan and bill nothing. */
export const isPlan = (id: string) => planProviders.some(([provider]) => provider === id.split('/', 1)[0]);
/** A provider, or a `provider/model` id, whose models a signed-in account lists. */
export const isAccount = (id: string) => accountProviders.some(([provider]) => provider === id.split('/', 1)[0]);
export const providerNames = new Map<string, string>([...accountProviders, ...localProviders, ...publicProviders, [customProvider, 'Custom']]);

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
  const provider = id.split('/', 1)[0];
  // Claude Code only ever lacks credit where Anthropic's Console bills it.
  const page = `${provider === claudeCodeProvider ? claudeApiProvider : provider}_billing`;
  return billingPages.find(known => known === page) ?? null;
}

/** The catalog's display name, else the model part of a `provider/model` id. */
export function modelName(id: string, facts?: Pick<Model, 'name'> | null): string {
  const name = facts?.name?.trim();
  if (name) return name;
  const split = id.indexOf('/');
  return split > 0 ? id.slice(split + 1) : id;
}

/** Short, readable model name from a `provider/model` id (e.g. `openai-codex/gpt-6-luna` -> `GPT-6 Luna`). */
export function readableModelName(id: string, facts?: Pick<Model, 'name'> | null): string {
  const raw = modelName(id, facts).trim();
  if (!raw) return '';
  const leaf = raw.includes('/') ? raw.slice(raw.lastIndexOf('/') + 1) : raw;
  if (/[A-Z\s]/.test(leaf)) return leaf;
  const clean = leaf.replace(/-20\d{6}$/, '');
  const tokens = clean.split('-').filter(Boolean);
  const out: string[] = [];
  for (let i = 0; i < tokens.length; i++) {
    const tok = tokens[i]!;
    if (/^gpt$/i.test(tok) && tokens[i + 1] && /^\d/.test(tokens[i + 1]!)) {
      out.push(`GPT-${tokens[++i]}`);
    } else if (/^gpt$/i.test(tok)) {
      out.push('GPT');
    } else if (/^\d+$/.test(tok) && out.length > 0 && /^\d+$/.test(tokens[i - 1] ?? '') && Number(tok) < 10) {
      out[out.length - 1] = `${out[out.length - 1]}.${tok}`;
    } else if (/^[a-z]/.test(tok) && !/^o\d/.test(tok)) {
      out.push(tok[0]!.toUpperCase() + tok.slice(1));
    } else {
      out.push(tok);
    }
  }
  return out.join(' ');
}

/** Whether a role may take `id`: an account's model only while the signed-in account lists it in `listed`. */
export function canAssignModel(id: string, listed: readonly Model[] | null): boolean {
  return !isAccount(id) || (listed?.some((model) => model.id === id) ?? false);
}

/** The model moru suggests for `use` among one provider's `models`. */
export function recommendedFor<T extends Pick<Model, 'recommended'>>(models: readonly T[], use: ModelUse): T | undefined {
  return models.find((model) => model.recommended?.includes(use));
}

/** `models` with the one moru suggests for `use` first. */
export function recommendedFirst<T extends Pick<Model, 'recommended'>>(models: readonly T[], use: ModelUse | null): readonly T[] {
  const first = use && recommendedFor(models, use);
  return first ? [first, ...models.filter((model) => model !== first)] : models;
}

/** `models` with the model matching `id` first, if it is in the list. */
export function modelFirst<T extends Pick<Model, 'id'>>(models: readonly T[], id: string | null | undefined): readonly T[] {
  if (!id) return models;
  const first = models.find((model) => model.id === id);
  return first ? [first, ...models.filter((model) => model !== first)] : models;
}

/** The account's best picture reader for `provider` from `ai_connections`, when one is reported. */
export function pictureReaderFor(connections: readonly AiConnection[], provider: string): string | null {
  const id = provider.trim();
  return connections.find((item) => item.provider === id && item.models?.pictures)?.models?.pictures ?? null;
}

/** The use a role's model is suggested for, if moru suggests one. */
export function roleUse(role: ModelRole): Exclude<ModelUse, 'long_chat'> | null {
  return role === 'translate_model' || role === 'lead_model' || role === 'review_model' ? role : null;
}
