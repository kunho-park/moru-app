<script lang="ts">
  import { Check, Folder, FolderOpen } from '@lucide/svelte';
  import { tick } from 'svelte';
  import { errorDetail, shownPath, type LanguagePair } from './ipc';
  import { isLocalProvider, isPlan } from './providers';
  import { accountCause } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';
  import { maxUnits, worldText, type WorldField, type WorldProposal, type WorldScan } from './worldCopy';
  import Window from './Window.svelte';

  let { wb, close }: { wb: WorkbenchState; close: () => void } = $props();
  const id = $props.id();
  type Operation = 'scan' | 'translate' | 'copy';
  type Row = { field: WorldField; value: string; hasSuggestion: boolean; checked: boolean };
  let scan = $state.raw<WorldScan | null>(null);
  let review = $state.raw<{ pair: LanguagePair; model: string | null; proposal: WorldProposal | null } | null>(null);
  let rows = $state<Row[]>([]);
  let busy = $state<Operation | null>(null);
  let problem = $state.raw<unknown>(null);
  let output = $state<string | null>(null);
  let page = $state(0);
  const pageSize = 20;
  let t = $derived(worldText(wb.locale));
  let model = $derived(wb.settings?.translate_model ?? '');
  // Free or plan-covered runs say so; a paid model's numbers come with its native prompt.
  let cost = $derived.by(() => {
    const provider = model.split('/', 1)[0] ?? '';
    return isLocalProvider(provider) ? wb.text.localCost : isPlan(provider) ? wb.text.planQuota : null;
  });
  let selected = $derived(rows.filter((row) => row.checked && isEdited(row)));
  let pages = $derived(Math.ceil(rows.length / pageSize));
  let shown = $derived(rows.slice(page * pageSize, (page + 1) * pageSize));
  let unsupported = $derived(scan?.unsupported.reduce((sum, chunk) => sum + chunk.count, 0) ?? 0);
  let errorTitle = $derived(errorLabel(problem));

  function errorLabel(error: unknown) {
    const cause = accountCause(wb.text, error);
    if (cause) return cause;
    const code = errorDetail(error).split(':', 1)[0] ?? '';
    if (code === 'world-pair') return wb.text.invalidPair;
    return Object.hasOwn(t, code) ? t[code as keyof typeof t] : wb.text.error;
  }

  async function perform(operation: Operation, action: () => Promise<void>) {
    if (busy) return;
    busy = operation;
    problem = null;
    try { await action(); }
    catch (error) {
      if (errorDetail(error) !== 'Cancelled by the user.') problem = error;
    } finally { busy = null; }
  }

  async function focusHeading(part: 'world' | 'review' | 'output') {
    await tick();
    document.getElementById(`${id}-${part}`)?.focus();
  }

  function chooseWorld() {
    return perform('scan', async () => {
      const picked = await wb.client.call('world_scan', {});
      if (!picked) return;
      scan = picked;
      review = null;
      rows = [];
      page = 0;
      output = null;
      void focusHeading('world');
    });
  }

  function openReview(world: WorldScan, pair: LanguagePair, model: string | null, proposal: WorldProposal | null) {
    const suggestions = new Map(proposal?.changes.map(({ id, text }) => [id, text]));
    rows = world.fields.map((field) => ({ field, value: suggestions.get(field.id) ?? '', hasSuggestion: suggestions.has(field.id), checked: false }));
    review = { pair, model, proposal };
    page = 0;
    output = null;
    void focusHeading('review');
  }

  function manualReview() {
    if (scan && !busy) openReview(scan, wb.pair, null, null);
  }

  function translate() {
    const world = scan;
    if (!world?.fields.length || !model || !wb.validPair) return;
    const pair = wb.pair;
    const chosenModel = model;
    return perform('translate', async () => {
      const proposal = await wb.client.call('world_translate', { digest: world.digest, ...pair, model: chosenModel });
      openReview(world, pair, chosenModel, proposal);
    });
  }

  function isEdited(row: Row) {
    return Boolean(row.value.trim()) && row.value !== row.field.source;
  }

  function selectPage() {
    for (const row of shown) if (isEdited(row)) row.checked = true;
  }

  function writeCopy() {
    const world = scan;
    if (!world || !selected.length) return;
    const changes = selected.map(({ field, value }) => ({ id: field.id, text: value }));
    return perform('copy', async () => {
      const destination = await wb.client.call('world_copy', { digest: world.digest, changes });
      if (destination) {
        output = destination;
        void focusHeading('output');
      }
    });
  }
</script>

<Window title={wb.text.world} closeLabel={wb.text.close} {close} locked={busy !== null} width={920}>
  <div class="world stack">
    <section class="world-summary stack" aria-label={t.choose}>
      <div class="actions justify-between">
        <h3 id={`${id}-world`} tabindex="-1" class="world-name"><Folder size={18} strokeWidth={1.5} aria-hidden="true" />{scan ? shownPath(scan.world) : wb.text.noFolder}</h3>
        <button class={['control', { primary: !scan }]} type="button" disabled={busy !== null} onclick={chooseWorld}>{t.choose}</button>
      </div>
      {#if scan}
        <p class="factline">{wb.number(scan.regions)} {t.regions} · {wb.number(scan.chunks)} {t.chunks} · {wb.number(scan.fields.length)} {wb.text.strings}</p>
        {#if unsupported}
          <details class="detail-text">
            <summary class="warning-text">{wb.number(unsupported)} · {t.unsupported}</summary>
            <ul>
              {#each scan.unsupported as chunk (`${chunk.compression}:${chunk.external}`)}
                <li>{chunk.external ? t.external : t.compression} <code>{chunk.compression}</code> · {wb.number(chunk.count)}</li>
              {/each}
            </ul>
          </details>
        {/if}
        {#if !scan.fields.length}<p class="subtle" role="status">{t.empty}</p>{/if}
      {:else}
        <p class="detail-text">{t.closed}</p>
        <p class="factline">{t.scope}</p>
      {/if}
    </section>
    <p class="detail-text">{t.local}</p>

    {#if busy}
      <p class="factline" role="status">{busy === 'scan' ? t.scan : busy === 'translate' ? t.translating : t.copying}</p>
    {/if}
    {#if problem}
      <div class="issue stack" role="alert">
        <p class="danger-text">{errorTitle}</p>
        <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{errorDetail(problem)}</pre></details>
      </div>
    {/if}

    {#if scan?.fields.length && !review}
      <section class="world-actions stack" aria-label={t.translate}>
        <div class="actions">
          <span class="mono" title={wb.text.sourceLocale}>{wb.pair.source}</span><span aria-hidden="true">→</span>
          <span class="mono" title={wb.text.targetLocale}>{wb.pair.target}</span>
          <span class="subtle">·</span><span class="mono" title={wb.text.translateModel}>{model || wb.text.noModel}</span>
          {#if cost}<span class="subtle">·</span><span>{cost}</span>{/if}
        </div>
        {#if !wb.validPair}<p class="danger-text">{wb.text.invalidPair}</p>{/if}
        <p class="detail-text">{t.privacy}</p>
        <div class="actions justify-end">
          <button class="control primary" type="button" disabled={busy !== null} onclick={manualReview}>{t.manual}</button>
          <button class="control" type="button" disabled={busy !== null || !model || !wb.validPair} onclick={translate}>{t.translate}</button>
        </div>
      </section>
    {/if}

    {#if review && !output}
      <section class="inspection stack" aria-label={wb.text.review} aria-busy={busy !== null}>
        <div class="actions justify-between">
          <h3 id={`${id}-review`} tabindex="-1" class="font-semibold">{wb.text.review} <span class="count">{wb.number(rows.length)}</span></h3>
          <span class="factline mono">{review.pair.source} → {review.pair.target}{#if review.model} · {review.model}{/if}</span>
        </div>
        {#if review.proposal && !review.proposal.changes.length}
          <p class="warning-text" role="status">{t.noProposals}</p>
          {#if !rows.some(isEdited)}
            <div class="stack">
              <p class="detail-text">{t.privacy}</p>
              <div class="actions">
                <button class="control" type="button" disabled={busy !== null || !model || !wb.validPair} onclick={translate}>{wb.text.retranslate}</button>
                {#if cost}<span class="factline">{cost}</span>{/if}
              </div>
            </div>
          {/if}
        {/if}
        {#if review.proposal?.provider_error}
          <details class="detail-text" role="status">
            <summary class="warning-text">{t.providerError}</summary>
            <pre class="raw-error mono">{review.proposal.provider_error}</pre>
          </details>
        {/if}
        <div class="actions justify-between">
          <p class="factline">{t.review}</p>
          <button class="control quiet" type="button" disabled={busy !== null || !shown.some(isEdited)} onclick={selectPage}>{wb.text.selectShown}</button>
        </div>
        <div class="world-table">
          <div class="compare-head" aria-hidden="true"><span>{wb.text.source} · {review.pair.source}</span><span>{wb.text.target} · {review.pair.target}</span></div>
          {#each shown as row (row.field.id)}
            {@const kind = t[row.field.kind]}
            <article class={['world-row', { selected: row.checked && isEdited(row) }]}>
              <div class="row-heading">
                <label class="inline-check">
                  <input type="checkbox" aria-label={`${wb.text.selected} · ${kind} · ${row.field.id}`}
                    bind:checked={row.checked} disabled={busy !== null || !isEdited(row)} />
                  <strong>{kind}{#if row.field.part !== null} · {wb.number(row.field.part)}{/if}</strong>
                </label>
                <code class="mono location">{row.field.id}</code>
              </div>
              <div class="comparison">
                <p class="source" lang={review.pair.source.replaceAll('_', '-')} dir="auto"><span class="sr-only">{wb.text.source}: </span>{row.field.source}</p>
                <div class="stack">
                  <label class="field-label">
                    <span class="sr-only">{wb.text.target} · {kind} · {row.field.id}</span>
                    <textarea class="field" maxlength={maxUnits[row.field.kind]} rows={row.field.kind === 'book_page' || row.field.kind === 'display_text' ? 4 : 2}
                      disabled={busy !== null} bind:value={row.value} oninput={() => (row.checked = false)} lang={review.pair.target.replaceAll('_', '-')} dir="auto"></textarea>
                  </label>
                  {#if review.proposal && !row.hasSuggestion}<p class="factline">{t.noProposal}</p>{/if}
                </div>
              </div>
            </article>
          {/each}
        </div>
        {#if pages > 1}
          <nav class="actions justify-end" aria-label={wb.text.review}>
            <button class="control" type="button" disabled={busy !== null || page === 0} onclick={() => (page -= 1)}>{wb.text.previous}</button>
            <span class="factline" role="status">{wb.number(page + 1)} / {wb.number(pages)}</span>
            <button class="control" type="button" disabled={busy !== null || page + 1 === pages} onclick={() => (page += 1)}>{wb.text.next}</button>
          </nav>
        {/if}
      </section>
      <div class="actions justify-end copy-bar">
        <span class="factline" role="status">{wb.text.selected} · {wb.number(selected.length)}</span>
        <button class="control primary" type="button" disabled={busy !== null || !selected.length} onclick={writeCopy}>
          <FolderOpen size={16} strokeWidth={1.5} />{t.destination}
        </button>
      </div>
    {/if}

    {#if output}
      <section class="result stack" role="status">
        <h3 id={`${id}-output`} tabindex="-1" class="actions font-semibold ok-text"><Check size={16} />{t.done}</h3>
        <code class="location mono">{shownPath(output)}</code>
      </section>
    {/if}
  </div>
</Window>

<style>
  .world, .world-table, .comparison > * { min-width: 0; }
  .world :is(button, input, textarea, summary, [tabindex='-1']):focus-visible { outline: 2px solid var(--cream); outline-offset: 1px; }
  .world-summary { padding-bottom: 12px; border-bottom: 1px solid var(--line); }
  .world-name { display: flex; gap: 8px; align-items: center; font-size: var(--text-md); font-weight: 650; overflow-wrap: anywhere; }
  .world-name :global(svg) { flex: none; color: var(--cream); }
  .world-actions { padding-block: 12px; border-top: 1px solid var(--line-soft); }
  .issue, .result { padding: 12px; border-inline-start: 2px solid var(--danger); background: var(--danger-soft); }
  .result { border-color: var(--ok); background: var(--sage-soft); }
  .count { color: var(--fg-muted); margin-inline-start: 4px; font-variant-numeric: tabular-nums; }
  .inspection { gap: 8px; }
  .compare-head, .comparison { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; padding-inline: 12px; }
  .compare-head { padding-block: 8px; font-size: var(--text-xs); color: var(--fg-muted); background: var(--bg-deep); }
  .world-row { padding-block: 8px 12px; border-bottom: 1px solid var(--line-soft); }
  .world-row.selected { background: color-mix(in srgb, var(--cream) 8%, var(--surface)); box-shadow: inset 2px 0 var(--cream); }
  .row-heading { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; padding: 0 12px 8px; }
  .inline-check { display: inline-flex; gap: 8px; align-items: center; }
  .inline-check input { accent-color: var(--cream); }
  .row-heading code { color: var(--fg-muted); font-size: var(--text-xs); }
  .location { overflow-wrap: anywhere; }
  .source { white-space: pre-wrap; overflow-wrap: anywhere; color: var(--fg-2); line-height: var(--leading-body); }
  .comparison textarea { resize: vertical; width: 100%; font-size: var(--text-sm); line-height: var(--leading-body); }
  .copy-bar { position: sticky; bottom: 0; padding: 8px 0; border-top: 1px solid var(--line); background: var(--surface); }
</style>
