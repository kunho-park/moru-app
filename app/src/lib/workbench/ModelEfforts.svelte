<script lang="ts">
  import { unavailableEffort, type EffortChoice, type EffortRow } from './modelEfforts';
  import { providerName } from './providers';
  import { settingsCopy } from './settingsCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, rows, loading, name, disabled, choose }: {
    wb: WorkbenchState; rows: readonly EffortRow[]; loading: (id: string) => boolean; name: (id: string) => string;
    disabled: boolean; choose: (id: string, value: EffortChoice) => void;
  } = $props();
  const id = $props.id();
  let copy = $derived(settingsCopy[wb.locale]);
</script>

{#if rows.length}
  <section aria-labelledby={`${id}-title`} class="efforts">
    <h3 id={`${id}-title`}>{copy.efforts}</h3>
    {#each rows as row, index (row.id)}
      {@const checking = loading(row.id)}
      {@const stale = unavailableEffort(row)}
      {@const status = checking ? wb.text.loading : stale ? copy.unavailable : !row.levels ? copy.unknown : !row.levels.length ? copy.fixed : ''}
      <div class="effort-row">
        <label for={`${id}-${index}`} title={row.id}><strong>{name(row.id)}</strong> <small>{providerName(row.id)}</small></label>
        {#if status}<small id={`${id}-status-${index}`} class={['status', { stale: stale && !checking }]}>{status}</small>{/if}
        <select id={`${id}-${index}`} class="field" aria-label={`${copy.effort}: ${name(row.id)}`}
          aria-describedby={status ? `${id}-status-${index}` : undefined} value={row.value}
          disabled={disabled || checking || (!row.levels?.length && !row.value)}
          onchange={event => {
            const value = event.currentTarget.value;
            const choice = value === '' ? '' : row.levels?.find(level => level === value);
            if (choice !== undefined) choose(row.id, choice);
          }}>
          <option value="">{copy.automatic}</option>
          {#if stale && row.value}<option value={row.value} disabled>{copy[row.value]}</option>{/if}
          {#each row.levels ?? [] as level (level)}<option value={level}>{copy[level]}</option>{/each}
        </select>
      </div>
    {/each}
  </section>
{/if}

<style>
  .efforts { margin-block: var(--space-3); min-width: 0; }
  h3 { margin-block-end: var(--space-2); color: var(--fg); font-size: var(--text-base); font-weight: 650; }
  .effort-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; grid-template-areas: 'name control' 'status control'; column-gap: var(--space-2); align-items: center; min-height: 44px; padding: var(--space-2) 0; border-block-start: 1px solid var(--line-soft); }
  label { grid-area: name; overflow-wrap: anywhere; font-size: var(--text-sm); color: var(--fg-2); }
  label strong { font-weight: 600; color: var(--fg); }
  small { font-size: var(--text-xs); color: var(--fg-muted); }
  select { grid-area: control; width: auto; max-width: 13em; min-width: 0; }
  .status { grid-area: status; }
  .status.stale { color: var(--cream); }
</style>
