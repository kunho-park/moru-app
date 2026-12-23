import { ChatGptConnection } from './chatgpt.svelte';
import { ClaudeCodeConnection } from './claudeCode.svelte';
import { CodexConnection } from './codex.svelte';
import type { DesktopClient, Model } from './ipc';
import { canAssignModel } from './providers';

/** Every sign-in in place of an API key, for whoever asks about a provider or a `provider/model` id. */
export class PlanConnections {
  readonly chatgpt: ChatGptConnection;
  readonly codex: CodexConnection;
  readonly claude: ClaudeCodeConnection;
  readonly all: readonly (ChatGptConnection | CodexConnection | ClaudeCodeConnection)[];
  /** What the signed-in accounts list. */
  models = $derived.by((): readonly Model[] => this.all.flatMap((plan) => plan.models ?? []));

  constructor(client: DesktopClient) {
    this.chatgpt = new ChatGptConnection(client);
    this.codex = new CodexConnection(client);
    this.claude = new ClaudeCodeConnection(client);
    this.all = [this.chatgpt, this.codex, this.claude];
  }

  mount(): () => void {
    const stops = this.all.map((plan) => plan.mount());
    return () => { for (const stop of stops) stop(); };
  }

  refresh(): void {
    for (const plan of this.all) void plan.refresh();
  }

  /** The sign-in behind `id`, if there is one. */
  of(id: string): ChatGptConnection | CodexConnection | ClaudeCodeConnection | null {
    const provider = id.split('/', 1)[0];
    return this.all.find((plan) => plan.provider === provider) ?? null;
  }

  find(id: string): Model | undefined { return this.of(id)?.models?.find((model) => model.id === id); }
  loading(id: string): boolean { return this.of(id)?.catalog.state === 'loading'; }
  canAssign(id: string): boolean { return canAssignModel(id, this.of(id)?.models ?? null); }
}
