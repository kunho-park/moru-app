<script lang="ts">
  import { Check, ChevronDown, ChevronRight, CircleAlert, ScanText } from '@lucide/svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import type { WorkbenchState } from './state.svelte';
  import { rowKey, type Job } from './ipc';
  import { reviewCopy } from './reviewCopy';
  import { blocked } from './reviewText';
  import type { Category } from './ReviewDesk.svelte';
  import ReviewDiff from './ReviewDiff.svelte';
  import Notice from './Notice.svelte';

  let { wb, job }: { wb: WorkbenchState; job: Job } = $props();
  let d = $derived(wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  let t = $derived(reviewCopy(wb.locale));
  let model = $derived(wb.settings?.review_model || wb.settings?.translate_model || job.model);
  let choosing = $state(false);
  let open = new SvelteSet<Category>();
  const expandedSamples = new SvelteSet<Category>();
  function toggle(c: Category) { if (open.has(c)) open.delete(c); else open.add(c); }
  function choose() {
    if (!d) return;
    choosing = true;
    d.aiChosen.clear();
    for (const category of d.aiGroups.keys()) open.add(category);
  }
  async function inspect() {
    const desk = d;
    if (!desk) return;
    choosing = false; open.clear(); expandedSamples.clear();
    await desk.reviewAI(model);
    const first = desk.aiGroups.has('terminology') ? 'terminology' : desk.aiGroups.keys().next().value;
    if (first) open.add(first);
  }
  let total = $derived(d ? [...d.aiGroups.values()].reduce((sum, group) => sum + group.length, 0) : 0);
  let unchanged = $derived(d?.aiResult?.findings.filter(f => !f.changed).length ?? 0);
  let duration = $derived(new Intl.NumberFormat(wb.locale, {style:'unit', unit:'second', unitDisplay:'short', maximumFractionDigits:1}));
</script>

{#if d}
  <section class="assistant" class:results={d.aiResult && !d.aiConsent && d.busy !== 'ai'} data-review-proposals aria-label={t.ai}>
    <div class="step">
      {#if d.aiError}<CircleAlert size={15} class="danger-text" />{:else if d.aiResult}<Check size={15} class="ok-text" />{:else}<ScanText size={15} />{/if}
      <strong>{t.ai}</strong>
      <span class="step-detail">{d.aiAttempted && (d.aiResult || d.busy === 'ai') ? `${wb.number(d.aiAttempted)} ${t.rows}` : (model || wb.text.noModel)}</span>
      {#if d.aiElapsed !== null}<span class="time" title={t.elapsed}>{duration.format(d.aiElapsed / 1000)}</span>{/if}
    </div>
    {#if d.aiError}<Notice text={wb.text} notice={{title:'error', detail:d.aiError}} dismiss={() => { if (d) d.aiError = null; }} />{/if}
    {#if d.busy === 'ai'}
      <div class="card" role="status"><b>{t.inspecting}</b><span>{wb.number(d.aiAttempted)} {t.rows} · {d.aiModel}</span></div>
    {:else if d.aiConsent}
      <div class="card">
        <b>{t.candidates} · {wb.number(d.aiCandidates.length)}</b>
        {#if !d.loaded}<span role="status">{d.busy ? wb.text.reviewBusy : wb.text.error}</span>
        {:else if !d.aiEligible.length}<span>{d.aiScope ? t.noEligible : t.noIssues}</span>
        {:else}
          <div class="facts"><span>{d.aiScope ? wb.text.selected : t.issues} · {wb.number(d.aiEligible.length)}</span><span>{model || wb.text.noModel}</span></div>
          <details><summary>{t.candidates} · {wb.number(d.aiCandidates.length)}</summary><ul class="scope-list">{#each d.aiCandidates as r (rowKey(r.id))}<li><code>{r.id.file} · {r.id.key}</code></li>{/each}</ul></details>
          {#if d.aiPages > 1}<div class="acts"><button class="control" disabled={d.aiCurrentPage === 0 || !!d.busy} onclick={() => { if (d) d.aiPage = d.aiCurrentPage - 1; }}>{wb.text.previous}</button><span>{wb.number(d.aiCurrentPage + 1)} / {wb.number(d.aiPages)}</span><button class="control" disabled={d.aiCurrentPage + 1 >= d.aiPages || !!d.busy} onclick={() => { if (d) d.aiPage = d.aiCurrentPage + 1; }}>{wb.text.next}</button></div>{/if}
          <p>{t.modelRows} {wb.text.spendNotice}</p><span class="subtle">{wb.text.noEstimate}</span>
        {/if}
        <div class="acts"><button class="control primary" disabled={!!d.busy || !model || !d.loaded || !d.aiCandidates.length || job.is_mock} onclick={inspect}>{t.inspect} · {wb.number(d.aiCandidates.length)}</button><button class="control quiet" disabled={d.busy === 'save'} onclick={() => { if (d) d.aiConsent = false; }}>{wb.text.cancel}</button></div>
      </div>
    {:else if d.aiResult}
      <div class="card result-card" aria-live="polite">
        <b>{t.findings} {wb.number(total)}{#if unchanged}<small> · {t.unchanged} {wb.number(unchanged)}</small>{/if}</b>
        {#if total}
          <div class="groups" role="region" aria-label={t.findings}>{#each d.aiGroups as [category, changes] (category)}
            <button class="group" aria-expanded={open.has(category)} onclick={() => toggle(category)}>
              {#if open.has(category)}<ChevronDown size={14} />{:else}<ChevronRight size={14} />{/if}{t[category]}<span>{wb.number(changes.length)}</span>
            </button>
            {#if open.has(category)}<ul class="diffs">{#each (choosing || expandedSamples.has(category) ? changes : changes.slice(0,1)) as c (rowKey(c.id))}
              <li>
                {#if choosing}<label class="pick"><input type="checkbox" disabled={!!d.busy || blocked(c)} checked={d.aiChosen.has(rowKey(c.id))} onchange={(e) => e.currentTarget.checked ? d?.aiChosen.add(rowKey(c.id)) : d?.aiChosen.delete(rowKey(c.id))} /><code title={c.id.file}>{c.id.key}</code></label>{:else}<code title={c.id.file}>{c.id.key}</code>{/if}
                <ReviewDiff before={c.before} after={c.after} beforeLabel={wb.text.before} afterLabel={wb.text.after} stacked />
                {#if c.issues.length}<details><summary class={blocked(c) ? 'danger-text' : 'warning-text'}>{blocked(c) ? wb.text.cannotApply : wb.text.warning}</summary>{#each c.issues as issue, i (i)}<p>{issue.message}</p>{/each}</details>{/if}
              </li>
            {/each}{#if !choosing && !expandedSamples.has(category) && changes.length > 1}<li><button class="again" onclick={() => expandedSamples.add(category)}>{t.more} · {wb.number(changes.length - 1)}</button></li>{/if}</ul>{/if}
          {/each}</div>
        {/if}
        {#if d.aiResult.preview.failures.length}<details><summary class="danger-text">{wb.text.failed} · {wb.number(d.aiResult.preview.failures.length)}</summary><ul class="scope-list">{#each d.aiResult.preview.failures as f (rowKey(f.id))}<li><code>{f.id.file} · {f.id.key}</code><p>{f.errors.join(' · ')}</p></li>{/each}</ul></details>{/if}
        {#if total}<div class="acts">
          {#if choosing}
            <button class="control primary" disabled={!!d.busy || !d.aiChosen.size} onclick={() => d?.applyAI(false)}>{wb.text.apply} · {wb.number(d.aiChosen.size)}</button>
            <button class="control" disabled={!!d.busy} onclick={() => choosing = false}>{wb.text.cancel}</button>
          {:else}
            <button class="control primary" disabled={!!d.busy || !d.aiApplicable.length} onclick={() => d?.applyAI(true)}>{t.applyAll} · {wb.number(d.aiApplicable.length)}</button>
            <button class="control" disabled={!d.aiApplicable.length || !!d.busy} onclick={choose}>{t.choose}</button>
          {/if}
        </div>{/if}
        <button class="again" disabled={!!d.busy || job.is_mock} onclick={() => d?.requestAI()}>{t.inspect}</button>
      </div>
    {:else}
      <div class="card"><b>{t.issues} {d.loaded ? wb.number(d.counts.failed + d.counts.warning) : '—'}</b>
        {#if job.is_mock}<span>{wb.text.mockJob}</span>{:else if d.loaded && !d.counts.failed && !d.counts.warning}<span>{t.noIssues}</span>{:else}<div class="acts"><button class="control" disabled={!!d.busy} onclick={() => d?.requestAI()}>{t.inspect}</button></div>{/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .assistant { display: grid; min-width: 0; gap: 8px; }
  .assistant.results { display:flex; flex-direction:column; flex:0 1 auto; min-height:196px; }
  .results .step { flex:none; }
  .card.result-card { display:flex; flex-direction:column; min-height:0; gap:8px; }
  .step, .card { border: 1px solid var(--line); border-radius: var(--radius-card); }
  .step { display: flex; align-items: center; gap: 8px; min-height: 35px; padding: 6px 12px; font-size: var(--text-xs); }
  .step strong, .time { flex: none; } .step-detail { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--fg-muted); }
  .time { margin-left:auto; color: var(--fg-muted); }
  .card { display: grid; gap: 10px; padding: 12px; background: var(--surface); font-size: var(--text-sm); }
  .card > b { font-size: var(--text-base); } .facts, .acts, .pick { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .facts, small, details, .again { color: var(--fg-muted); font-size: var(--text-xs); }
  .groups { min-height:34px; max-height:32dvh; overflow:auto; scrollbar-width:thin; border:1px solid var(--line-soft); border-radius:var(--radius-control); background:var(--bg-deep); }
  .groups button:focus-visible { outline-offset:-2px; }
  .group { display: flex; align-items: center; width: 100%; min-height: 34px; gap: 8px; padding: 6px 10px; text-align: start; border-top: 1px solid var(--line-soft); }
  .group:first-child { border: 0; } .group span { margin-inline-start: auto; color: var(--fg-muted); } .diffs { display:grid; gap:6px; padding:6px 9px; }
  code { display:block; color:var(--fg-muted); font:var(--text-xs)/1.5 var(--font-mono); overflow-wrap:anywhere; } .pick { flex-wrap:nowrap; align-items:baseline; }
  .acts .control { font-size:var(--text-xs); } .again { justify-self:start; text-decoration: underline; } summary { cursor:pointer; } .scope-list { max-height: 8em; overflow:auto; }
</style>
