<script lang="ts">
  import { Check, RefreshCw, Search, X } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { createSubscriber, SvelteMap } from 'svelte/reactivity';
  import type { WorkbenchState } from './state.svelte';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import type { ReviewDesk, ReviewTool, Term } from './ReviewDesk.svelte';
  import { reviewCopy } from './reviewCopy';
  import { blocked, changeMessages, occurrences, shownText } from './reviewText';
  import { unifyEdits, type NameGroup } from './reviewNames';
  import { modelName } from './providers';
  import { fmt } from './flowCopy';
  import RetranslatePrice from './RetranslatePrice.svelte';
  import ReviewDiff from './ReviewDiff.svelte';
  import ReviewIssues from './ReviewIssues.svelte';
  let { wb, d, job, mode, close, edit }: { wb: WorkbenchState; d: ReviewDesk; job: Job; mode: ReviewTool | null; close: () => void; edit: (row: ReviewRow) => void } = $props();
  const uid = $props.id();
  let t = $derived(reviewCopy(wb.locale));
  let find = $state(''), replacement = $state(''), query = $state('');
  let terms = $state.raw<Term[] | null>(null), termIndex = $state('');
  let term = $derived(terms?.[Number.parseInt(termIndex,10)] ?? null);
  let scoped = $state(untrack(() => d.selection.size > 0));
  let target = $derived(mode === 'term' ? term?.target ?? '' : replacement);
  // The native side picks the review model, else the job's own.
  let model = $derived(wb.settings?.review_model || job.model);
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
  let previewLimit = $state(12), failureLimit = $state(12);
  let affected = $derived(d.draftRows.reduce((sum,c) => sum + (find ? occurrences(c.before ?? '',find) : 1),0));
  // Rows that cannot be saved go last, so the changes that will apply are read first.
  let ordered = $derived(d.draftRows.toSorted((a, b) => Number(blocked(a)) - Number(blocked(b))));
  let blockedCount = $derived(d.draftRows.filter(blocked).length);
  // Keeping the source only means something for a row with no usable translation.
  let keepable = $derived((d.draft?.failures ?? []).flatMap(f => d.row(f.id) ?? []).filter(r => r.status === 'failed' || r.translated_text === null));
  let previewHeading = $state<HTMLElement>();
  const clock = createSubscriber(update => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });
  let elapsed = $derived.by(() => {
    const run = d.retranslating;
    if (!run) return '';
    clock();
    return wb.elapsed(Math.floor((Date.now() - run.started) / 1000));
  });
  // No pick means the most frequent rendering; null keeps the name as it is.
  const picks = new SvelteMap<string, string | null>();
  function chosen(g: NameGroup) {
    const pick = picks.get(g.key);
    return pick === null ? null : g.variants.find(v => v.head === pick)?.head ?? g.variants[0]!.head;
  }
  let edits = $derived(mode === 'unify' ? d.names.flatMap(g => { const head = chosen(g); return head === null ? [] : unifyEdits(g, head); }) : []);
  async function prepare() {
    if (mode === 'retranslate') await d.retranslate(picked);
    else await d.run('preview', async () => {
      const selected = scoped ? [...d.selection.values()].map(r => r.id) : null;
      if (mode === 'replace' && find) {
        d.stage(await d.client.call('review_replace', { id:d.id, filter:'all', find, replacement, rows:selected }));
      } else if (mode === 'term' && term && find) {
        d.stage(await d.client.call('review_term_replace', { id:d.id, term, find, rows:selected }));
      } else if (mode === 'unify' && edits.length) {
        d.stage(await d.client.call('review_edit', { id:d.id, edits }));
      }
    });
    previewLimit = 12; failureLimit = 12;
  }
  // Whatever made the preview, a row far down the table too, the person goes on in it.
  $effect(() => { if (d.draft) previewHeading?.focus(); });
  function lookup() {
    void d.run('preview', async () => {
      terms = await d.client.call('review_terms', {id:d.id, query});
      termIndex = terms.length === 1 ? '0' : ''; d.clearDraft();
    });
  }
  function fresh() { d.clearDraft(); previewLimit = 12; failureLimit = 12; }
  const rowCount = (n: number) => fmt(t.rows, { n: wb.number(n) });
  let picked = $derived([...d.selection.values()]);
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
  {#if d.retranslating}
    <section class="tools" aria-label={wb.text.retranslate} aria-busy="true">
      <div class="fields">
        <RefreshCw size={13} aria-hidden="true" />
        <strong role="status">{t.retranslating} · {d.retranslating.done === null ? '' : `${wb.number(d.retranslating.done)} / `}{rowCount(d.retranslating.rows)}</strong>
        {#if d.retranslating.switched}<span class="switched" title={d.retranslating.switched}>{wb.text.model_switched} · <strong>{modelName(d.retranslating.switched)}</strong></span>{/if}
        <span class="n">{wb.text.elapsed} {elapsed}</span>
        {#if d.retranslating.control}<button class="control" disabled={d.retranslating.stopping} onclick={() => d.stopRetranslate()}><X size={13} />{d.retranslating.stopping ? t.stopping : t.stop}</button>{/if}
      </div>
    </section>
  {:else}
    <section class="tools" aria-label={wb.text.retranslate}>
      <div class="fields">
        <strong>{wb.text.retranslate} · {rowCount(d.selection.size)}</strong>
        <span class="model" title={model}>{model ? modelName(model) : wb.text.noModel}</span>
        {#if !job.is_mock}<RetranslatePrice {wb} {d} rows={picked} />{/if}
        <button class="control primary commit" disabled={!d.selection.size || !!d.busy || job.is_mock || !model} onclick={prepare}>{wb.text.retranslate}</button>
        <button class="control quiet" disabled={!!d.busy} onclick={close}>{wb.text.cancel}</button>
      </div>
    </section>
  {/if}
{:else if mode === 'unify' && !d.draft}
  <section class="tools" aria-label={t.unify}>
    {#if d.names.length}
      <div class="fields bar"><strong>{t.unify} · {wb.number(d.names.length)}</strong><span class="n">{rowCount(edits.length)}</span><button class="control" disabled={!!d.busy || !edits.length} onclick={prepare}>{t.prepare}</button></div>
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
    <div class="fields head"><h3 tabindex="-1" bind:this={previewHeading}>{wb.text.preview}{d.draftRows.length ? ` · ${rowCount(d.draftRows.length)}` : ''}</h3>
      {#if d.draftRows.length && (mode === 'term' || mode === 'replace')}<span>{t.occurrences} {wb.number(affected)}</span>{/if}
      {#if blockedCount}<span class="danger-text">{t.blocked} {wb.number(blockedCount)}</span>{/if}
      {#if d.draftSwitched}<span class="switched" title={d.draftSwitched}>{wb.text.model_switched} · <strong>{modelName(d.draftSwitched)}</strong></span>{/if}
      {#if d.chosen.size}<button class="control primary commit" disabled={!!d.busy} onclick={async () => { await d.applyDraft(); if (!d.draft) close(); }}><Check size={14} />{wb.text.apply} · {wb.number(d.chosen.size)}</button>{/if}
      <button class={['icon-control quiet', { commit: !d.chosen.size }]} aria-label={wb.text.close} title={wb.text.close} disabled={!!d.busy} onclick={fresh}><X size={14} /></button>
    </div>
    {#if d.draft.failures.length}
      <div class="failures">
        <div class="fields"><strong class="danger-text">{wb.text.failed} · {wb.number(d.draft.failures.length)}</strong>
          {#if keepable.length > 1}<button class="control" disabled={!!d.busy} onclick={() => d.keepSource(keepable)}>{t.keepSource} · {wb.number(keepable.length)}</button>{/if}
        </div>
        <ul class="examples">{#each d.draft.failures.slice(0, failureLimit) as f (rowKey(f.id))}
          {@const row = d.row(f.id)}
          <li class="failure">
            <div>
              <code title={f.id.file}>{f.id.key}</code>
              {#if row}<p class="source-text" lang={job.source.replaceAll('_','-')}>{row.source_text}</p>{/if}
              <ReviewIssues {wb} messages={f.errors} source={row?.source_text ?? ''} tone="bad" fallback={wb.text.failed} />
            </div>
            {#if row}<div class="fields">
              {#if keepable.includes(row)}<button class="control" disabled={!!d.busy} onclick={() => d.keepSource([row])}>{t.keepSource}</button>{/if}
              <button class="control" disabled={!!d.busy} onclick={() => edit(row)}>{t.typeIt}</button>
            </div>{/if}
          </li>
        {/each}</ul>
        {#if failureLimit < d.draft.failures.length}<button class="control" onclick={() => failureLimit += 20}>{t.more}</button>{/if}
      </div>
    {/if}
    {#if d.draftRows.length}<ul class="examples">{#each ordered.slice(0,previewLimit) as c (rowKey(c.id))}
      {@const row = d.row(c.id)}
      <li>
      <label><input type="checkbox" checked={d.chosen.has(rowKey(c.id))} disabled={!!d.busy || blocked(c)} title={blocked(c) ? t.blocked : undefined} onchange={(e) => e.currentTarget.checked ? d.chosen.add(rowKey(c.id)) : d.chosen.delete(rowKey(c.id))} /><code title={c.id.file}>{c.id.key}</code></label>
      <ReviewDiff before={row?.translated_text === c.before ? shownText(row) : c.before} after={c.after} beforeLabel={wb.text.before} afterLabel={wb.text.after} find={mode === 'term' || mode === 'replace' ? find : ''} replacement={target} />
      {#if c.issues.length}<ReviewIssues {wb} messages={changeMessages(c)} source={row?.source_text ?? ''} tone={blocked(c) ? 'bad' : 'warn'} fallback={blocked(c) ? t.blocked : wb.text.warning} />{/if}
    </li>{/each}</ul>{#if previewLimit < d.draftRows.length}<button class="control" onclick={() => previewLimit += 20}>{t.more}</button>{/if}
    {:else if !d.draft.failures.length}<p>{wb.text.noChanges}</p>{/if}
  </section>
{/if}
<style>
  .tools,.preview { padding: 12px 16px; background: var(--surface); font-size: var(--fs-xs); }
  .fields,.scope,label { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  form { margin-bottom: 8px; } .fields,.fields > * { min-width:0; } .field { min-height:40px; max-width:100%; } input.field { width:140px; } label { color:var(--fg-muted); }
  .canonical { color:var(--sage-strong); font-weight: 600; } .scope { flex-wrap:nowrap; gap:0; border:1px solid var(--line); border-radius:var(--radius-control); overflow:hidden; }
  .scope button { min-height:40px; padding:4px 10px; color:var(--fg-muted); } .scope button[aria-pressed='true'] { background:var(--cream-soft); color:var(--fg); } button:disabled { opacity:.55; }
  .n,.commit { margin-inline-start:auto; } .control { font-size:var(--fs-xs); }
  .model { overflow:hidden; text-overflow:ellipsis; white-space:nowrap; color:var(--fg-muted); }
  .switched { padding-inline-start:6px; border-inline-start:2px solid var(--info); color:var(--fg-2); overflow-wrap:anywhere; }
  .examples { display:grid; gap:8px; margin-top:10px; } code { display:block; font:var(--fs-xs)/1.5 var(--font-mono); color:var(--fg-muted); overflow-wrap:anywhere; }
  .preview { background:var(--surface); } h3 { font-size:var(--fs-sm); font-weight:650; margin:0; scroll-margin-block-start:calc(var(--chrome-h) + 24px); outline:none; }
  .head { padding-block:4px 8px; background:var(--surface); }
  .failures { margin-top:8px; padding-bottom:8px; border-bottom:1px solid var(--line-soft); }
  .failure { display:grid; grid-template-columns:minmax(0,1fr) auto; align-items:start; gap:6px 12px; }
  .source-text { color:var(--fg-2); font-size:var(--fs-sm); overflow-wrap:anywhere; white-space:pre-wrap; }
  .bar { padding-block:4px 8px; } .names { display:grid; gap:4px; } .empty,small { color:var(--fg-muted); } small { font-weight:400; font-variant-numeric:tabular-nums; }
  .name { display:flex; flex-wrap:wrap; align-items:center; gap:6px; padding-block:6px; border-top:1px solid var(--line-soft); } .source { flex:0 0 150px; min-width:0; overflow-wrap:anywhere; color:var(--fg); font-weight:600; }
  .name label { flex-wrap:nowrap; gap:6px; min-height:40px; padding:4px 10px; border:1px solid var(--line); border-radius:var(--radius-control); color:var(--fg-2); } .name label.on { border-color:var(--cream); background:var(--cream-soft); color:var(--fg); }
  @media(max-width:950px) { .tools,.preview { padding:10px 12px; } input.field { width:110px; } .source { flex-basis:100%; } .failure { grid-template-columns:minmax(0,1fr); } }
</style>
