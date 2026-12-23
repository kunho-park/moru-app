import { ChatGptConnection } from './chatgpt.svelte';
import { CodexConnection } from './codex.svelte';
import type { DesktopClient, Model } from './ipc';
import { canAssignModel, chatgptProvider, codexProvider } from './providers';

/** Both sign-ins to a ChatGPT plan, for whoever asks about a provider or a `provider/model` id. */
export class PlanConnections {
  readonly chatgpt: ChatGptConnection;
  readonly codex: CodexConnection;
  /** What the signed-in accounts list. */
  models = $derived.by((): readonly Model[] => [...(this.chatgpt.models ?? []), ...(this.codex.models ?? [])]);

  constructor(client: DesktopClient) {
    this.chatgpt = new ChatGptConnection(client);
    this.codex = new CodexConnection(client);
  }

  mount(): () => void {
    const stops = [this.chatgpt.mount(), this.codex.mount()];
    return () => { for (const stop of stops) stop(); };
  }

  refresh(): void {
    void this.chatgpt.refresh();
    void this.codex.refresh();
  }

  /** The sign-in behind `id`, if a plan serves it. */
  of(id: string): ChatGptConnection | CodexConnection | null {
    const provider = id.split('/', 1)[0];
    return provider === chatgptProvider ? this.chatgpt : provider === codexProvider ? this.codex : null;
  }

  find(id: string): Model | undefined { return this.of(id)?.models?.find((model) => model.id === id); }
  loading(id: string): boolean { return this.of(id)?.catalog.state === 'loading'; }
  canAssign(id: string): boolean { return canAssignModel(id, this.of(id)?.models ?? null); }
}
