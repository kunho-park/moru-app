<script lang="ts">
  import { Check, ChevronDown } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { flowCopy } from './flowCopy';
  import { errorDetail } from './ipc';
  import { settingsCopy } from './settingsCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const rows = [
    ['auto_upload', 'share'],
    ['share_mods', 'shareMods'],
    ['propose_terms', 'propose'],
    ['report_errors', 'errors'],
    ['report_untranslatable', 'unsupported'],
  ] as const;
  type Key = typeof rows[number][0];
  const heading = $props.id();
  let copy = $derived(settingsCopy[wb.locale]);
  let f = $derived(flowCopy(wb.locale));
  let pending = $state.raw<{ key: Key; value: boolean } | null>(null);
  let saved = $state(false);
  let problem = $state<string | null>(null);
  let mounted = true;
  onDestroy(() => { mounted = false; });

  function labelFor(label: typeof rows[number][1]): string {
    if (label === 'shareMods') return f.setShareMods;
    return copy[label];
  }

  async function change(key: Key) {
    if (!wb.settings || pending) return;
    const value = !wb.settings[key];
    pending = { key, value };
    saved = false;
    problem = null;
    try {
      await wb.saveSettingsPatch({ [key]: value });
      saved = true;
    } catch (error) {
      problem = errorDetail(error);
      if (!mounted) wb.notice = { title: 'error', detail: `${copy.saveError} ${problem}` };
    } finally { pending = null; }
  }
</script>

<section class="participation" aria-labelledby={heading}>
  <header>
    <h3 id={heading}>{copy.participation}</h3>
    <span class="feedback" role="status">
      {#if pending}{wb.text.saving}{:else if saved}<Check size={14} aria-hidden="true" />{wb.text.saved}{/if}
    </span>
  </header>
  {#if wb.settings}
    <div class="options">
      {#each rows as [key, label] (key)}
        <div class="switch-row">
          <span class="switch-label">{labelFor(label)}</span>
          <button
            class="switch-btn"
            type="button"
            role="switch"
            aria-label={labelFor(label)}
            aria-checked={pending?.key === key ? pending.value : wb.settings[key]}
            disabled={!!pending}
            onclick={() => change(key)}
          ></button>
        </div>
      {/each}
    </div>
    <details>
      <summary><ChevronDown aria-hidden="true" size={14} />{copy.scope}<span class="site">moru.gg</span></summary>
      <dl>
        <div><dt>{copy.published}</dt><dd>{copy.publishedItems}</dd></div>
        <div><dt>{copy.proposed}</dt><dd>{copy.proposedItems}</dd></div>
        <div><dt>{copy.reported}</dt><dd>{copy.reportedItems}</dd></div>
      </dl>
    </details>
  {:else}
    <p class="factline" role="status">{wb.text.loading}</p>
  {/if}
  {#if problem !== null}
    <p class="danger-text" role="alert">{copy.saveError}</p>
    <details><summary>{wb.text.raw}</summary><pre class="raw-error mono">{problem}</pre></details>
  {/if}
</section>

<style>
  .participation { min-width: 0; }
  header, summary, .feedback { display: flex; align-items: center; gap: 8px; }
  header { justify-content: space-between; margin-bottom: 8px; }
  h3 { margin: 0; font-size: var(--fs-md); font-weight: 650; }
  .feedback, details { color: var(--fg-muted); font-size: var(--fs-xs); }
  .options { border-block: 1px solid var(--line-soft); }
  .options .switch-row { padding-inline: 0; }
  .options .switch-row + .switch-row { border-top: 1px solid var(--line-soft); }
  details { margin-top: 8px; }
  summary { width: fit-content; min-height: 40px; cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  details:not([open]) summary :global(svg) { transform: rotate(-90deg); }
  .site { color: var(--fg-subtle); }
  dl { display: grid; gap: 6px; margin: 6px 0 0; }
  dl div { display: flex; gap: 10px; }
  dt { flex: none; min-width: 3.5em; color: var(--fg-2); font-weight: 600; }
  dd { margin: 0; }
</style>
