<script lang="ts">
  import { Check, Search, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { SvelteMap } from 'svelte/reactivity';
  import type { WorkbenchState } from './state.svelte';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import type { ReviewDesk, ReviewTool, Term } from './ReviewDesk.svelte';
  import { reviewCopy } from './reviewCopy';
  import { blocked, diagnostic, occurrences } from './reviewText';
  import { unifyEdits, type NameGroup } from './reviewNames';
  import ReviewDiff from './ReviewDiff.svelte';
  let { wb, d, job, mode, close }: { wb: WorkbenchState; d: ReviewDesk; job: Job; mode: ReviewTool | null; close: () => void } = $props();
  const uid = $props.id();
  let t = $derived(reviewCopy(wb.locale));
  let find = $state(''), replacement = $state(''), query = $state('');
  let terms = $state.raw<Term[] | null>(null), termIndex = $state('');
  let term = $derived(terms?.[Number.parseInt(termIndex,10)] ?? null);
  let scoped = $state(untrack(() => d.selection.size > 0));
  let target = $derived(mode === 'term' ? term?.target ?? '' : replacement);
  let matches = $derived.by(() => {
    const first: ReviewRow[] = [];
    let count = 0;
    if (!d.draft && mode === 'replace' && find && find !== replacement) {
      for (const r of scoped ? d.selection.values() : d.rows) {
        const n = r.translated_text === null ? 0 : occurrences(r.translated_text, find);
        count += n;
        if (n && first.length < 3) first.push(r);
      }
    }
    return {first, count};
  });
  let previewLimit = $state(12);
  let affected = $derived(d.draftRows.reduce((sum,c) => sum + (find ? occurrences(c.before ?? '',find) : 1),0));
  // Rows that cannot be saved go last, so the changes that will apply are read first.
  let ordered = $derived(d.draftRows.toSorted((a, b) => Number(blocked(a)) - Number(blocked(b))));
  let blockedCount = $derived(d.draftRows.filter(blocked).length);
  let previewHeading = $state<HTMLElement>();
  // No pick means the most frequent rendering; null keeps the name as it is.
  const picks = new SvelteMap<string, string | null>();
  function chosen(g: NameGroup) {
    const pick = picks.get(g.key);
    return pick === null ? null : g.variants.find(v => v.head === pick)?.head ?? g.variants[0]!.head;
  }
  let edits = $derived(mode === 'unify' ? d.names.flatMap(g => { const head = chosen(g); return head === null ? [] : unifyEdits(g, head); }) : []);
  async function prepare() {
    await d.run('preview', async () => {
      const selected = scoped ? [...d.selection.values()].map(r => r.id) : null;
      if (mode === 'retranslate' && d.selection.size) {
        d.stage(await d.client.call('review_retranslate', { id:d.id, rows: [...d.selection.values()].map(r => r.id) }));
      } else if (mode === 'replace' && find) {
        d.stage(await d.client.call('review_replace', { id:d.id, filter:'all', find, replacement, rows:selected }));
      } else if (mode === 'term' && term && find) {
        d.stage(await d.client.call('review_term_replace', { id:d.id, term, find, rows:selected }));
      } else if (mode === 'unify' && edits.length) {
        d.stage(await d.client.call('review_edit', { id:d.id, edits }));
      }
      previewLimit = 12;
      await tick(); previewHeading?.focus();
    });
  }
  function lookup() {
    void d.run('preview', async () => {
      terms = await d.client.call('review_terms', {id:d.id, query});
      termIndex = terms.length === 1 ? '0' : ''; d.clearDraft();
    });
  }
  function fresh() { d.clearDraft(); previewLimit = 12; }
</script>
{#if mode === 'replace' || mode === 'term'}
  <section class="tools" aria-label={mode === 'term' ? t.terms : wb.text.replace}>
    {#if mode === 'term'}<form class="fields" onsubmit={(e) => { e.preventDefault(); if (!d.busy) lookup(); }}>
      <label>{t.glossary}<input class="field" bind:value={query} disabled={!!d.busy} oninput={() => { terms = null; termIndex = ''; fresh(); }} /></label>
      <button class="control" disabled={!!d.busy}><Search size={13} />{t.searchTerms}</button>
      {#if terms?.length}<select class="field" aria-label={t.pickTerm} bind:value={termIndex} onchange={fresh} disabled={!!d.busy}><option value="">{t.pickTerm}</option>{#each terms as item, i (i)}<option value={String(i)}>{item.source} → {item.target}{item.key_scope.length ? ` · ${item.key_scope.join(', ')}` : ''}</option>{/each}</select>
      {:else if terms}<span role="status">{t.noTerms}</span>{/if}
    </form>{/if}
    <div class="fields">
      <label>{t.find}<input class="field" aria-label={wb.text.find} bind:value={find} disabled={!!d.busy} oninput={fresh} /></label>
      {#if mode === 'replace'}<label>{t.replace}<input class="field" aria-label={wb.text.replacement} bind:value={replacement} disabled={!!d.busy} oninput={fresh} /></label>{:else if term}<span class="canonical">→ {term.target}</span>{/if}
      <div class="scope"><button aria-pressed={!scoped} disabled={!!d.busy} onclick={() => { scoped = false; fresh(); }}>{t.allTranslations}</button><button aria-pressed={scoped} disabled={!d.selection.size || !!d.busy} onclick={() => { scoped = true; fresh(); }}>{wb.text.selected} {wb.number(d.selection.size)}</button></div>
      {#if !d.draft}<span class="n">{mode === 'replace' ? `${t.occurrences} ${wb.number(matches.count)}` : ''}</span><button class="control" disabled={!!d.busy || !find || (scoped && !d.selection.size) || (mode === 'replace' ? !matches.count : !term || find === target)} onclick={prepare}>{t.prepare}</button>{/if}
    </div>
    {#if !d.draft && matches.first.length}<ul class="examples">{#each matches.first as r (rowKey(r.id))}<li><code title={r.id.file}>{r.id.key}</code><ReviewDiff before={r.translated_text} after={(r.translated_text ?? '').replaceAll(find, () => replacement)} beforeLabel={wb.text.before} afterLabel={wb.text.after} {find} {replacement} /></li>{/each}</ul>{/if}
  </section>
{:else if mode === 'retranslate' && !d.draft}
  <section class="tools consent"><strong>{wb.text.retranslate} · {wb.number(d.selection.size)}</strong><span>{wb.settings?.review_model || job.model || wb.text.noModel} · {wb.text.noEstimate}</span>
    <p>{t.modelRows} {wb.text.spendNotice}</p>
    <div class="fields"><button class="control primary" disabled={!d.selection.size || !!d.busy || job.is_mock || !(wb.settings?.review_model || job.model)} onclick={prepare}>{wb.text.retranslate}</button><button class="control" disabled={!!d.busy} onclick={close}>{wb.text.cancel}</button></div>
  </section>
{:else if mode === 'unify' && !d.draft}
  <section class="tools" aria-label={t.unify}>
    {#if d.names.length}
      <div class="fields bar"><strong>{t.unify} · {wb.number(d.names.length)}</strong><span class="n">{wb.number(edits.length)} {t.rows}</span><button class="control" disabled={!!d.busy || !edits.length} onclick={prepare}>{t.prepare}</button></div>
      <div class="names">{#each d.names as g, i (g.key)}
        {@const head = chosen(g)}
        <div class="name" role="radiogroup" aria-labelledby={`${uid}-${i}`}>
          <span class="source" id={`${uid}-${i}`} lang={job.source.replaceAll('_','-')}>{g.source} <small>{wb.number(g.members.length)}</small></span>
          {#each g.variants as v (v.head)}<label class={{ on: head === v.head }}><input type="radio" name={`${uid}-${i}`} checked={head === v.head} disabled={!!d.busy} onchange={() => picks.set(g.key, v.head)} /><span lang={job.target.replaceAll('_','-')}>{v.head}</span><small>{wb.number(v.rows)}</small></label>{/each}
          <label class={{ on: head === null }}><input type="radio" name={`${uid}-${i}`} checked={head === null} disabled={!!d.busy} onchange={() => picks.set(g.key, null)} />{t.keep}</label>
        </div>
      {/each}</div>
    {:else}<p class="empty" role="status">{t.noNames}</p>{/if}
  </section>
{/if}
{#if d.draft}
  <section class="preview" aria-label={wb.text.preview}>
    <div class="fields"><h3 tabindex="-1" bind:this={previewHeading}>{wb.text.preview} · {wb.number(d.draftRows.length)} {t.rows}</h3>
      {#if mode === 'term' || mode === 'replace'}<span>{t.occurrences} {wb.number(affected)}</span>{/if}
      {#if blockedCount}<span class="danger-text">{t.blocked} {wb.number(blockedCount)}</span>{/if}
      <button class="control primary commit" disabled={!d.chosen.size || !!d.busy} onclick={async () => { await d.applyDraft(); if (!d.draft) close(); }}><Check size={14} />{wb.text.apply} · {wb.number(d.chosen.size)}</button>
      <button class="icon-control quiet" aria-label={wb.text.close} disabled={!!d.busy} onclick={fresh}><X size={14} /></button>
    </div>
    {#if d.draft.failures.length}<details><summary class="danger-text">{wb.text.failed} · {wb.number(d.draft.failures.length)}</summary>{#each d.draft.failures as f (rowKey(f.id))}<p><code>{f.id.file} · {f.id.key}</code>{f.errors.join(' · ')}</p>{/each}</details>{/if}
    {#if d.draftRows.length}<ul class="examples">{#each ordered.slice(0,previewLimit) as c (rowKey(c.id))}<li>
      <label><input type="checkbox" checked={d.chosen.has(rowKey(c.id))} disabled={!!d.busy || blocked(c)} onchange={(e) => e.currentTarget.checked ? d.chosen.add(rowKey(c.id)) : d.chosen.delete(rowKey(c.id))} /><code title={c.id.file}>{c.id.key}</code></label>
      <ReviewDiff before={c.before} after={c.after} beforeLabel={wb.text.before} afterLabel={wb.text.after} find={mode === 'term' || mode === 'replace' ? find : ''} replacement={target} />
      {#if c.issues.length}<details><summary class={blocked(c) ? 'danger-text' : 'warning-text'}>{blocked(c) ? wb.text.cannotApply : wb.text.warning}</summary>{#each c.issues as issue, i (i)}<p>{diagnostic(issue.message, t) ?? issue.message}</p>{/each}</details>{/if}
    </li>{/each}</ul>{#if previewLimit < d.draftRows.length}<button class="control" onclick={() => previewLimit += 20}>{t.more}</button>{/if}{:else}<p>{wb.text.noChanges}</p>{/if}
  </section>
{/if}
<style>
  .tools,.preview { padding: 8px 16px 10px; background: var(--surface-2); border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .fields,.scope,label { display: flex; align-items: center; gap: 7px; flex-wrap: wrap; }
  form { margin-bottom: 6px; } .fields,.fields > * { min-width:0; } .field { min-height:30px; max-width:100%; } input.field { width:110px; } label { color:var(--fg-muted); }
  .canonical { color:var(--sage-strong); } .scope { flex-wrap:nowrap; gap:0; border:1px solid var(--line); border-radius:var(--radius-control); overflow:hidden; }
  .scope button { min-height:26px; padding:3px 7px; color:var(--fg-muted); } .scope button[aria-pressed='true'] { background:var(--cream-soft); color:var(--fg); } button:disabled { opacity:.65; }
  .n,.commit { margin-inline-start:auto; } .control,.icon-control { min-height:27px; padding:3px 7px; font-size:var(--text-xs); }
  .examples { display:grid; gap:6px; margin-top:8px; } code { display:block; font:var(--text-xs)/1.5 var(--font-mono); color:var(--fg-muted); overflow-wrap:anywhere; }
  .consent { display:grid; gap:5px; } .preview { background:var(--surface); } h3 { font-size:var(--text-sm); font-weight:600; } summary { cursor:pointer; }
  .bar { position:sticky; top:0; z-index:1; margin-top:-8px; padding-block:8px 6px; background:var(--surface-2); } .names { display:grid; } .empty,small { color:var(--fg-muted); } small { font-weight:400; font-variant-numeric:tabular-nums; }
  .name { display:flex; flex-wrap:wrap; align-items:center; gap:4px 6px; padding-block:4px; border-top:1px solid var(--line-soft); } .source { flex:0 0 150px; min-width:0; overflow-wrap:anywhere; color:var(--fg); font-weight:600; }
  .name label { flex-wrap:nowrap; gap:5px; min-height:26px; padding:2px 8px 2px 6px; border:1px solid var(--line); border-radius:var(--radius-control); color:var(--fg-2); } .name label.on { border-color:var(--cream); background:var(--cream-soft); color:var(--fg); }
  @media(max-width:950px) { .tools,.preview { padding:7px 10px; } input.field { width:86px; } .bar { margin-top:-7px; padding-top:7px; } .source { flex-basis:100%; } }
</style>
