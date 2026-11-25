import type { DesktopClient, Model } from './ipc';
import { chatgptProvider } from './providers';

/** Only request facts for the current unique IDs, never once per catalogue row or effort edit. */
export function selectedModelFacts(client: DesktopClient, selected: () => readonly string[]) {
  const key = $derived([...new Set(selected().filter(id => /^[^/\s]+\/\S+$/.test(id) && !id.startsWith(`${chatgptProvider}/`)))].sort().join('\n'));
  let response = $state.raw<{ key: string; models: readonly Model[] } | null>(null);
  $effect(() => {
    const request = key;
    if (!request) return;
    let active = true;
    void client.call('model_facts', { ids: request.split('\n') }).then(
      models => { if (active) response = { key: request, models }; },
      () => { if (active) response = { key: request, models: [] }; },
    );
    return () => { active = false; };
  });
  return {
    get loading() { return !!key && response?.key !== key; },
    find(id: string) { return response?.key === key ? response.models.find(model => model.id === id) : undefined; },
  };
}
