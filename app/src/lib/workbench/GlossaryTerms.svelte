<script lang="ts">
  import { BookOpen, Search } from '@lucide/svelte';
  import { errorDetail, type ReviewTerm } from './ipc';
  import { settingsCopy } from './settingsCopy';
  import { jobName, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  type Loaded = { key: string; terms: readonly ReviewTerm[] } | { key: string; problem: string };
  let copy = $derived(settingsCopy[wb.locale]);
  // The selected job's glossary, else the latest job's: its own terms and the user's.
  let job = $derived(wb.job ?? wb.jobs[0] ?? null);
  let running = $derived(job !== null && (job.state === 'running' || wb.liveId === job.id));
  let query = $state('');
  let loaded = $state.raw<Loaded | null>(null);
  let request = $derived(job && !running ? JSON.stringify([job.id, query.trim()]) : null);
  let current = $derived(loaded?.key === request ? loaded : null);
  let scoped = $derived(current && 'terms' in current && current.terms.some(term => term.key_scope.length));

  $effect(() => {
    const key = request;
    if (!key) return;
    const [id, text] = JSON.parse(key) as [string, string];
    let active = true;
    const timer = window.setTimeout(() => {
      wb.serial(id, () => wb.client.call('review_terms', { id, query: text })).then(
        terms => { if (active) loaded = { key, terms }; },
        error => { if (active) loaded = { key, problem: errorDetail(error) }; },
      );
    }, text ? 250 : 0);
    return () => { active = false; window.clearTimeout(timer); };
  });
</script>

<section class="terms" aria-label={copy.jobTerms}>
  {#if job}
    <p class="factline">{copy.jobTerms} · <strong class="name-original">{jobName(job)}</strong>{#if current && 'terms' in current}{' · '}{wb.number(current.terms.length)}{/if}</p>
    {#if running}
      <p class="factline" role="status">{copy.termsLocked}</p>
    {:else}
      <label class="search"><Search size={14} aria-hidden="true" />
        <input type="search" bind:value={query} placeholder={copy.termSearch} aria-label={copy.termSearch} autocomplete="off" spellcheck="false" /></label>
      {#if !current}
        <p class="factline" role="status">{copy.termsLoading}</p>
      {:else if 'problem' in current}
        <div class="danger-text" role="alert">{copy.termsError}
          <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{current.problem}</pre></details>
        </div>
      {:else if !current.terms.length}
        <p class="factline" role="status">{copy.noTerms}</p>
      {:else}
        <div class="table-wrap">
          <table>
            <thead><tr><th>{wb.text.source}</th><th>{wb.text.target}</th>{#if scoped}<th>{copy.keyScope}</th>{/if}</tr></thead>
            <tbody>
              {#each current.terms as term (JSON.stringify([term.source, term.target, term.key_scope]))}
                <tr><td>{term.source}</td><td>{term.target}</td>{#if scoped}<td class="mono">{term.key_scope.join(' · ')}</td>{/if}</tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    {/if}
  {:else}
    <p class="factline">{copy.noTerms}</p>
  {/if}
  <div><button class="control" type="button" onclick={() => wb.openTools('glossary')}><BookOpen size={15} strokeWidth={1.5} aria-hidden="true" />{copy.editTerms}</button></div>
</section>

<style>
  .terms { display: grid; gap: 12px; max-width: 720px; }
  .factline strong { color: var(--fg); font-weight: 600; }
  .search { display: flex; align-items: center; gap: 8px; width: min(100%, 360px); min-height: 36px; padding: 0 10px; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--surface); color: var(--fg-muted); }
  .search:focus-within { outline: 2px solid var(--cream); }
  .search input { flex: 1; min-width: 0; background: transparent; color: var(--fg); font-size: var(--text-sm); outline: none; }
  .table-wrap { max-height: min(56vh, 36rem); overflow: auto; border: 1px solid var(--line); border-radius: var(--radius-card); }
  table { width: 100%; border-collapse: collapse; font-size: var(--text-sm); color: var(--fg-2); }
  thead th { position: sticky; top: 0; background: var(--surface); color: var(--fg-muted); font-size: var(--text-xs); font-weight: 500; text-align: start; }
  th, td { padding: 8px 10px; text-align: start; overflow-wrap: anywhere; }
  tbody tr { border-top: 1px solid var(--line-soft); }
  td:first-child { color: var(--fg); }
  td.mono { font: var(--text-xs)/1.45 var(--font-mono); color: var(--fg-muted); }
</style>
