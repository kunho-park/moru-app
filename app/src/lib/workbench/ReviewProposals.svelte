<script lang="ts">
  import { Check, ChevronDown, ChevronRight, CircleAlert, ScanText } from '@lucide/svelte';
  import { createSubscriber, SvelteSet } from 'svelte/reactivity';
  import type { WorkbenchState } from './state.svelte';
  import { rowKey, type Job } from './ipc';
  import { reviewCopy } from './reviewCopy';
  import { blocked, changeMessages, diagnostic, shownText } from './reviewText';
  import { modelName } from './providers';
  import { accountCause } from './signIn.svelte';
  import type { Category } from './ReviewDesk.svelte';
  import ReviewDiff from './ReviewDiff.svelte';
  import ReviewIssues from './ReviewIssues.svelte';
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
  let next = $derived(d?.aiNext.length ?? 0);
  // What ended the queue before its last row, unless the person did.
  let stopped = $derived.by(() => {
    const pause = d?.aiEnd?.stopped;
    if (!pause || pause.reason === 'user') return null;
    return [wb.text[pause.reason], accountCause(wb.text, pause.detail)].filter(Boolean).join(' · ');
  });
  // What each chain moved to in this round, the reviewer's and the merge model's: the model that answered.
  let switched = $derived(Object.entries(Object.fromEntries(d?.aiResult?.switches.map(s => [s.role, s.to]) ?? [])));
  // While it goes, the header shows how far it has come.
  let detail = $derived(d?.aiRun ? `${wb.number(d.aiRun.done)} / ${wb.number(d.aiRun.total)} ${t.rows}` : model ? modelName(model) : wb.text.noModel);
  const clock = createSubscriber(update => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });
  let elapsed = $derived.by(() => {
    if (d?.aiStarted != null) {
      clock();
      return wb.elapsed(Math.floor((Date.now() - d.aiStarted) / 1000));
    }
    return d?.aiElapsed == null ? null : wb.elapsed(Math.ceil(d.aiElapsed / 1000));
  });
</script>

{#if d}
  <section class={['assistant', { results: d.aiResult && !d.aiConsent && d.busy !== 'ai' }]} data-review-proposals aria-label={t.ai}>
    <div class="step">
      {#if d.aiError}<CircleAlert size={15} class="danger-text" />{:else if d.aiResult}<Check size={15} class="ok-text" />{:else}<ScanText size={15} />{/if}
      <strong>{t.ai}</strong>
      <span class="step-detail" title={model}>{detail}</span>
      {#if elapsed}<span class="time" title={wb.text.elapsed}>{elapsed}</span>{/if}
    </div>
    {#if d.aiError}<Notice text={wb.text} notice={{title:'error', cause:diagnostic(d.aiError, t) ?? undefined, detail:d.aiError}} dismiss={() => { if (d) d.aiError = null; }} />{/if}
    {#if stopped}<p class="switched">{stopped}</p>{/if}
    {#if d.busy === 'ai'}
      <div class="card" role="status"><b>{t.inspecting}</b><span>{modelName(d.aiModel)}{#if d.aiRun?.usage?.cost}{` · ${wb.money(d.aiRun.usage.cost)}`}{/if}{#if d.aiRun?.failed}{` · ${wb.text.failed} ${wb.number(d.aiRun.failed)}`}{/if}</span>
        <div class="acts"><button class="control" disabled={!d.aiRun?.control || d.aiRun.stopping === 'cancel'} onclick={() => d?.stopAI()}>{d.aiRun?.stopping ? t.stopNow : t.stop}</button></div></div>
    {:else if d.aiConsent}
      <div class="card">
        <b>{t.ai}{next ? ` · ${wb.number(next)} ${t.rows}` : ''}</b>
        {#if !d.loaded}{#if d.busy}<span role="status">{wb.text.reviewBusy}</span>{:else}<div class="acts"><button class="control" onclick={() => d?.reload()}>{wb.text.refresh}</button></div>{/if}
        {:else if !next}<span>{d.aiScope ? t.noEligible : t.noIssues}</span>
        {:else}
          <div class="facts"><span>{d.aiScope ? wb.text.selected : t.issues} {wb.number(next)}</span><span title={model}>{model ? modelName(model) : wb.text.noModel}</span></div>
          <details><summary>{t.candidates} · {wb.number(next)}</summary><ul class="scope-list">{#each d.aiNext.slice(0, 100) as r (rowKey(r.id))}<li><code>{r.id.file} · {r.id.key}</code></li>{/each}</ul></details>
        {/if}
        <div class="acts"><button class="control primary" disabled={!!d.busy || !model || !d.loaded || !next || job.is_mock} onclick={inspect}>{t.inspect}{next ? ` · ${wb.number(next)}` : ''}</button><button class="control quiet" disabled={d.busy === 'save'} onclick={() => { if (d) d.aiConsent = false; }}>{wb.text.cancel}</button></div>
      </div>
    {:else if d.aiResult}
      <div class="card result-card" aria-live="polite">
        <b>{t.findings} {wb.number(total)}{#if unchanged}<small>{` · ${t.unchanged} ${wb.number(unchanged)}`}</small>{/if}</b>
        {#each switched as [role, to] (role)}
          <p class="switched" title={to}>{role === 'review_merge' ? `${wb.text.review_merge_model} · ` : ''}{wb.text.model_switched} · <strong>{modelName(to)}</strong></p>
        {/each}
        {#if d.aiResult.merge_error}<Notice text={wb.text} notice={{title:'error', cause:t.mergeFailed, detail:d.aiResult.merge_error}} />{/if}
        {#if total}
          <div class="groups" role="region" aria-label={t.findings}>{#each d.aiGroups as [category, changes] (category)}
            <button class="group" aria-expanded={open.has(category)} onclick={() => toggle(category)}>
              {#if open.has(category)}<ChevronDown size={14} />{:else}<ChevronRight size={14} />{/if}{t[category]}<span>{wb.number(changes.length)}</span>
            </button>
            {#if open.has(category)}<ul class="diffs">{#each (choosing || expandedSamples.has(category) ? changes : changes.slice(0,1)) as c (rowKey(c.id))}
              {@const row = d.row(c.id)}
              <li>
                {#if choosing}<label class="pick"><input type="checkbox" disabled={!!d.busy || blocked(c)} title={blocked(c) ? t.blocked : undefined} checked={d.aiChosen.has(rowKey(c.id))} onchange={(e) => e.currentTarget.checked ? d?.aiChosen.add(rowKey(c.id)) : d?.aiChosen.delete(rowKey(c.id))} /><code title={c.id.file}>{c.id.key}</code></label>{:else}<code title={c.id.file}>{c.id.key}</code>{/if}
                <ReviewDiff before={row?.translated_text === c.before ? shownText(row) : c.before} after={c.after} beforeLabel={wb.text.before} afterLabel={wb.text.after} stacked />
                {#if c.issues.length}<ReviewIssues {wb} messages={changeMessages(c)} source={row?.source_text ?? ''} tone={blocked(c) ? 'bad' : 'warn'} fallback={blocked(c) ? t.blocked : wb.text.warning} />{/if}
              </li>
            {/each}{#if !choosing && !expandedSamples.has(category) && changes.length > 1}<li><button class="again" onclick={() => expandedSamples.add(category)}>{t.more} · {wb.number(changes.length - 1)}</button></li>{/if}</ul>{/if}
          {/each}</div>
        {/if}
        {#if d.aiResult.preview.failures.length}<details><summary class="danger-text">{wb.text.failed} · {wb.number(d.aiResult.preview.failures.length)}</summary><ul class="scope-list">{#each d.aiResult.preview.failures as f (rowKey(f.id))}<li><code>{f.id.file} · {f.id.key}</code><ReviewIssues {wb} messages={f.errors} source={d.row(f.id)?.source_text ?? ''} tone="bad" fallback={wb.text.failed} /></li>{/each}</ul></details>{/if}
        {#if d.aiApplicable.length}<div class="acts">
          {#if choosing}
            {#if d.aiChosen.size}<button class="control primary" disabled={!!d.busy} onclick={() => d?.applyAI(false)}>{wb.text.apply} · {wb.number(d.aiChosen.size)}</button>{/if}
            <button class="control" disabled={!!d.busy} onclick={() => choosing = false}>{wb.text.cancel}</button>
          {:else}
            <button class="control primary" disabled={!!d.busy} onclick={() => d?.applyAI(true)}>{t.applyAll} · {wb.number(d.aiApplicable.length)}</button>
            <button class="control" disabled={!!d.busy} onclick={choose}>{t.choose}</button>
          {/if}
        </div>{/if}
        {#if next}{#if !choosing}<div class="acts"><button class={['control', { primary: !d.aiApplicable.length }]} disabled={!!d.busy || !model || job.is_mock} onclick={inspect}>{t.inspect} · {wb.number(next)}</button></div>{/if}
        {:else}<button class="again" disabled={!!d.busy || job.is_mock} onclick={() => d?.requestAI()}>{t.inspect}</button>{/if}
      </div>
    {:else if d.aiError && next}
      <div class="card"><div class="acts"><button class="control primary" disabled={!!d.busy || !model || job.is_mock} onclick={inspect}>{t.retry} · {wb.number(next)} {t.rows}</button></div></div>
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
  .time { margin-left:auto; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .card { display: grid; gap: 10px; padding: 12px; background: var(--surface); font-size: var(--text-sm); }
  .card > b { font-size: var(--text-base); } .facts, .acts, .pick { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
  .facts, small, details, .again { color: var(--fg-muted); font-size: var(--text-xs); }
  .groups { min-height:34px; max-height:32dvh; overflow:auto; scrollbar-width:thin; border:1px solid var(--line-soft); border-radius:var(--radius-control); background:var(--bg-deep); }
  .groups button:focus-visible { outline-offset:-2px; }
  .group { display: flex; align-items: center; width: 100%; min-height: 34px; gap: 8px; padding: 6px 10px; text-align: start; border-top: 1px solid var(--line-soft); }
  .group:first-child { border: 0; } .group span { margin-inline-start: auto; color: var(--fg-muted); } .diffs { display:grid; gap:6px; padding:6px 9px; }
  code { display:block; color:var(--fg-muted); font:var(--text-xs)/1.5 var(--font-mono); overflow-wrap:anywhere; } .pick { flex-wrap:nowrap; align-items:baseline; }
  .acts .control { font-size:var(--text-xs); } .again { justify-self:start; align-self:flex-start; text-decoration: underline; } summary { cursor:pointer; } .scope-list { max-height: 8em; overflow:auto; }
  .switched { padding-inline-start: 8px; border-inline-start: 2px solid var(--info); color: var(--fg-2); font-size: var(--text-xs); overflow-wrap: anywhere; }
</style>
