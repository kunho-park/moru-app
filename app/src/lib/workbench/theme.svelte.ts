export type ThemeMode = 'dark' | 'light' | 'system';

const storageKey = 'moru:theme';

/** The theme the person picked in this window. */
export function readTheme(): ThemeMode | null {
  try {
    const raw = localStorage.getItem(storageKey);
    if (raw === 'dark' || raw === 'light' || raw === 'system') return raw;
  } catch { /* localStorage may be unavailable in tests */ }
  return null;
}

export class ThemePreference {
  mode = $state<ThemeMode>(readTheme() ?? 'dark');
  #systemLight = $state(false);
  resolved = $derived<'dark' | 'light'>(this.mode === 'system' ? (this.#systemLight ? 'light' : 'dark') : this.mode);

  constructor() {
    const query = globalThis.matchMedia?.('(prefers-color-scheme: light)');
    if (query) {
      this.#systemLight = query.matches;
      query.addEventListener('change', (event) => { this.#systemLight = event.matches; });
    }
  }

  set(next: ThemeMode): void {
    this.mode = next;
    try { localStorage.setItem(storageKey, next); } catch { /* optional */ }
  }

  apply(resolved = this.resolved): void {
    if (typeof document === 'undefined') return;
    if (resolved === 'light') document.documentElement.dataset.theme = 'light';
    else delete document.documentElement.dataset.theme;
    const meta = document.querySelector<HTMLMetaElement>('meta[name="color-scheme"]');
    if (meta) meta.content = resolved;
  }
}
