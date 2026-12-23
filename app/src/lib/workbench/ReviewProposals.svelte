<script lang="ts">
  import { Check, ChevronDown, ChevronRight, CircleAlert, ScanText, Trash2 } from '@lucide/svelte';
  import { createSubscriber, SvelteSet } from 'svelte/reactivity';
  import { rowKey, type Job } from './ipc';
  import Notice from './Notice.svelte';
  import { modelName } from './providers';
  import type { Category, ReviewDesk } from './ReviewDesk.svelte';
  import ReviewDiff from './ReviewDiff.svelte';
  import ReviewIssues from './ReviewIssues.svelte';
  import { reviewCopy } from './reviewCopy';
  import { blocked, changeMessages, diagnostic, shownText } from './reviewText';
  import { accountCause } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, job, deskOverride = null }: { wb: WorkbenchState; job: Job; deskOverride?: ReviewDesk | null } = $props();
  let d = $derived(deskOverride ?? (wb.reviewDesk?.id === job.id ? wb.reviewDesk : null));
  let t = $derived(reviewCopy(wb.locale));
  let model = $derived(wb.settings?.review_model || wb.settings?.translate_model || job.model);
  let choosing = $state(false);
  let open = new SvelteSet<Category>(['terminology']);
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
  let unchanged = $derived(d?.aiResult?.findings.filter((f) => !f.changed).length ?? 0);
  let next = $derived(d?.aiNext.length ?? 0);
  let stopped = $derived.by(() => {
    const pause = d?.aiEnd?.stopped;
    if (!pause || pause.reason === 'user') return null;
    return [wb.text[pause.reason], accountCause(wb.text, pause.detail)].filter(Boolean).join(' · ');
  });
  let switched = $derived(Object.entries(Object.fromEntries(d?.aiResult?.switches.map((s) => [s.role, s.to]) ?? [])));
  let detail = $derived(d?.aiRun ? `${wb.number(d.aiRun.done)} / ${wb.number(d.aiRun.total)} ${t.rows}` : model ? modelName(model) : wb.text.noModel);

  const clock = createSubscriber((update) => {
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
  <section class="proposals" data-review-proposals aria-label={t.ai}>
    <div class="prop-head">
      {#if d.aiError}<CircleAlert size={16} class="danger-text" />{:else if d.aiResult}<Check size={16} class="ok-text" />{:else}<ScanText size={16} />{/if}
      <strong>{t.ai}</strong>
      <span class="detail truncate" title={model}>{detail}</span>
      {#if elapsed}<span class="time">{elapsed}</span>{/if}
    </div>

    {#if d.aiError}
      <Notice text={wb.text} notice={{ title: 'error', cause: diagnostic(d.aiError, t) ?? undefined, detail: d.aiError }}
        dismiss={() => { if (d) d.aiError = null; }} />
    {/if}
    {#if stopped}<p class="switched">{stopped}</p>{/if}

    {#if d.busy === 'ai'}
      <div class="prop-card" role="status">
        <strong>{t.inspecting}</strong>
        <p class="fact-line">
          <span>{modelName(d.aiModel)}</span>
          {#if d.aiRun?.usage?.cost}<span>{wb.money(d.aiRun.usage.cost)}</span>{/if}
          {#if d.aiRun?.failed}<span>{wb.text.failed} {wb.number(d.aiRun.failed)}</span>{/if}
        </p>
        <div class="action-bar">
          <button type="button" class="btn btn-sm btn-secondary" disabled={!d.aiRun?.control || d.aiRun.stopping === 'cancel'} onclick={() => d?.stopAI()}>
            {d.aiRun?.stopping ? t.stopNow : t.stop}
          </button>
        </div>
      </div>

    {:else if d.aiConsent}
      <div class="prop-card">
        <strong>{t.ai}{next ? ` · ${wb.number(next)} ${t.rows}` : ''}</strong>
        {#if !d.loaded}
          {#if d.busy}<span role="status">{wb.text.reviewBusy}</span>
          {:else}<button type="button" class="btn btn-sm btn-secondary" onclick={() => d?.reload()}>{wb.text.refresh}</button>{/if}
        {:else if !next}
          <span class="fact-line">{d.aiScope ? t.noEligible : t.noIssues}</span>
        {:else}
          <p class="fact-line"><span>{d.aiScope ? wb.text.selected : t.issues} {wb.number(next)}</span></p>
          <details class="detail-text">
            <summary>{t.candidates} · {wb.number(next)}</summary>
            <ul class="scope-list">{#each d.aiNext.slice(0, 80) as r (rowKey(r.id))}<li class="mono">{r.id.file} · {r.id.key}</li>{/each}</ul>
          </details>
        {/if}
        <div class="action-bar">
          <button type="button" class="btn btn-sm btn-primary" disabled={!!d.busy || !model || !d.loaded || !next || job.is_mock} onclick={inspect}>
            {t.inspect}{next ? ` · ${wb.number(next)}` : ''}
          </button>
          <button type="button" class="btn btn-sm btn-ghost" disabled={d.busy === 'save'} onclick={() => { if (d) d.aiConsent = false; }}>
            {wb.text.cancel}
          </button>
        </div>
      </div>

    {:else if d.aiResult}
      <div class="prop-card" aria-live="polite">
        <div class="result-head">
          <strong>{t.findings} {wb.number(total)}{#if unchanged}<small> · {t.unchanged} {wb.number(unchanged)}</small>{/if}</strong>
          {#if total > 0}
            <button type="button" class="btn btn-sm btn-ghost" disabled={!!d.busy} onclick={() => d?.dismissAI()} title={t.dismiss}>
              <Trash2 size={14} aria-hidden="true" />{t.dismiss}
            </button>
          {/if}
        </div>

        {#each switched as [role, to] (role)}
          <p class="switched" title={to}>{role === 'review_merge' ? `${wb.text.review_merge_model} · ` : ''}{wb.text.model_switched} · <strong>{modelName(to)}</strong></p>
        {/each}
        {#if d.aiResult.merge_error}
          <Notice text={wb.text} notice={{ title: 'error', cause: t.mergeFailed, detail: d.aiResult.merge_error }} />
        {/if}

        {#if total > 0}
          <div class="groups">
            {#each d.aiGroups as [category, changes] (category)}
              <button type="button" class="group-btn" aria-expanded={open.has(category)} onclick={() => toggle(category)}>
                {#if open.has(category)}<ChevronDown size={14} />{:else}<ChevronRight size={14} />{/if}
                <span>{t[category]}</span>
                <span class="group-num">{wb.number(changes.length)}</span>
              </button>
              {#if open.has(category)}
                <ul class="diffs">
                  {#each (choosing || expandedSamples.has(category) ? changes : changes.slice(0, 3)) as c (rowKey(c.id))}
                    {@const row = d.row(c.id)}
                    <li>
                      {#if choosing}
                        <label class="pick">
                          <input type="checkbox" disabled={!!d.busy || blocked(c)} title={blocked(c) ? t.blocked : undefined}
                            checked={d.aiChosen.has(rowKey(c.id))}
                            onchange={(e) => e.currentTarget.checked ? d?.aiChosen.add(rowKey(c.id)) : d?.aiChosen.delete(rowKey(c.id))} />
                          <code title={c.id.file}>{c.id.key}</code>
                        </label>
                      {:else}
                        <code title={c.id.file}>{c.id.key}</code>
                      {/if}
                      <ReviewDiff before={row?.translated_text === c.before ? shownText(row) : c.before} after={c.after}
                        beforeLabel={wb.text.before} afterLabel={wb.text.after} stacked />
                      {#if c.issues.length}
                        <ReviewIssues {wb} messages={changeMessages(c)} source={row?.source_text ?? ''}
                          tone={blocked(c) ? 'bad' : 'warn'} fallback={blocked(c) ? t.blocked : wb.text.warning} />
                      {/if}
                    </li>
                  {/each}
                  {#if !choosing && !expandedSamples.has(category) && changes.length > 3}
                    <li>
                      <button type="button" class="btn btn-sm btn-ghost" onclick={() => expandedSamples.add(category)}>
                        {t.more} · {wb.number(changes.length - 3)}
                      </button>
                    </li>
                  {/if}
                </ul>
              {/if}
            {/each}
          </div>
        {/if}

        {#if d.aiApplicable.length > 0}
          <div class="action-bar">
            {#if choosing}
              {#if d.aiChosen.size > 0}
                <button type="button" class="btn btn-sm btn-primary" disabled={!!d.busy} onclick={() => d?.applyAI(false)}>
                  {wb.text.apply} · {wb.number(d.aiChosen.size)}
                </button>
              {/if}
              <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy} onclick={() => (choosing = false)}>
                {wb.text.cancel}
              </button>
            {:else}
              <button type="button" class="btn btn-sm btn-primary" disabled={!!d.busy} onclick={() => d?.applyAI(true)}>
                {t.applyAll} · {wb.number(d.aiApplicable.length)}
              </button>
              <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy} onclick={choose}>
                {t.choose}
              </button>
            {/if}
          </div>
        {/if}

        {#if next > 0 && !choosing}
          <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy || !model || job.is_mock} onclick={inspect}>
            {t.inspect} · {wb.number(next)}
          </button>
        {/if}
      </div>

    {:else}
      <div class="prop-card">
        <strong>{t.issues} {d.loaded ? wb.number(d.counts.failed + d.counts.warning) : '—'}</strong>
        {#if job.is_mock}
          <span class="fact-line">{wb.text.mockJob}</span>
        {:else if d.loaded && !d.counts.failed && !d.counts.warning}
          <span class="fact-line">{t.noIssues}</span>
        {:else}
          <div class="action-bar">
            <button type="button" class="btn btn-sm btn-secondary" disabled={!!d.busy} onclick={() => d?.requestAI()}>
              {t.inspect}
            </button>
          </div>
        {/if}
      </div>
    {/if}
  </section>
{/if}

<style>
  .proposals { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .prop-head { display: flex; align-items: center; gap: 8px; font-size: var(--fs-xs); color: var(--fg-2); }
  .prop-head strong { color: var(--fg); flex: none; }
  .detail { color: var(--fg-muted); min-width: 0; }
  .time { margin-inline-start: auto; color: var(--fg-subtle); font-variant-numeric: tabular-nums; }
  .prop-card { display: flex; flex-direction: column; gap: 10px; padding: 14px; border: 1px solid var(--line-soft); border-radius: var(--radius-card); background: var(--bg-deep); }
  .result-head { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
  .result-head small { color: var(--fg-muted); font-weight: 400; font-size: var(--fs-xs); }
  .groups { border: 1px solid var(--line-soft); border-radius: var(--radius-control); background: var(--surface); overflow: hidden; }
  .group-btn { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 40px; padding: 6px 12px; font-size: var(--fs-xs); font-weight: 600; color: var(--fg); border-top: 1px solid var(--line-soft); }
  .group-btn:first-child { border-top: none; }
  .group-num { margin-inline-start: auto; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .diffs { list-style: none; margin: 0; padding: 8px 12px; display: flex; flex-direction: column; gap: 10px; border-top: 1px solid var(--line-soft); }
  code { display: block; font-family: var(--font-mono); font-size: var(--fs-xs); color: var(--fg-muted); overflow-wrap: anywhere; }
  .pick { display: flex; align-items: center; gap: 8px; }
  .scope-list { max-height: 8em; overflow: auto; margin: 6px 0 0; padding-inline-start: 16px; }
  .switched { padding-inline-start: 8px; border-inline-start: 2px solid var(--info); color: var(--fg-2); font-size: var(--fs-xs); }
</style>
