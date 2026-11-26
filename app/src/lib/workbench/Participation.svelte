<script lang="ts">
  import { Check, ChevronDown } from '@lucide/svelte';
  import { onDestroy } from 'svelte';
  import { errorDetail } from './ipc';
  import { settingsCopy } from './settingsCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const rows = [['auto_upload', 'share'], ['propose_terms', 'propose'], ['report_errors', 'errors'], ['report_untranslatable', 'unsupported']] as const;
  type Key = typeof rows[number][0];
  const heading = $props.id();
  let copy = $derived(settingsCopy[wb.locale]);
  let pending = $state.raw<{ key: Key; value: boolean } | null>(null);
  let saved = $state(false);
  let problem = $state<string | null>(null);
  let mounted = true;
  onDestroy(() => { mounted = false; });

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
      {#if pending}{wb.text.saving}{:else if saved}<Check size={13} aria-hidden="true" />{wb.text.saved}{/if}
    </span>
  </header>
  {#if wb.settings}
    <div class="options">
      {#each rows as [key, label] (key)}
        <button class="option" type="button" role="switch" aria-checked={pending?.key === key ? pending.value : wb.settings[key]}
          aria-disabled={!!pending} onclick={() => change(key)}>
          <span>{copy[label]}</span><span class="switch" aria-hidden="true"></span>
        </button>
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
  header, .option, summary, .feedback { display: flex; align-items: center; gap: var(--space-2); }
  header { justify-content: space-between; margin-bottom: var(--space-2); }
  h3 { font-size: var(--text-base); font-weight: 650; }
  .feedback, details { color: var(--fg-muted); font-size: var(--text-xs); }
  .options { border-block: 1px solid var(--line); }
  .option { width: 100%; min-height: 44px; justify-content: space-between; padding: var(--space-2) var(--space-1); color: var(--fg-2); text-align: start; }
  .option + .option { border-top: 1px solid var(--line-soft); }
  .option:hover { background: var(--surface-2); }
  .option:focus-visible { outline-offset: -2px; }
  .option[aria-disabled='true'] { cursor: progress; }
  .switch { display: flex; align-items: center; width: 29px; height: 17px; padding: 2px; flex: none; color: var(--fg-muted); border: 1px solid var(--line-strong); border-radius: 99px; background: var(--bg-deep); }
  .switch::after { content: ''; width: 11px; height: 11px; border-radius: 50%; background: currentColor; }
  [aria-checked='true'] .switch { justify-content: flex-end; color: var(--on-sage); background: var(--sage); border-color: var(--sage); }
  details { margin-top: var(--space-2); }
  summary { width: fit-content; min-height: 44px; cursor: pointer; list-style: none; }
  summary::-webkit-details-marker { display: none; }
  details:not([open]) summary :global(svg) { transform: rotate(-90deg); }
  .site { color: var(--fg-subtle); }
  dl { display: grid; gap: var(--space-1); }
  dl div { display: flex; gap: var(--space-2); }
  dt { flex: none; min-width: 3em; color: var(--fg-2); }
  @media (forced-colors: active) { .switch { border-color: ButtonText; } .switch::after { background: ButtonText; } }
</style>
