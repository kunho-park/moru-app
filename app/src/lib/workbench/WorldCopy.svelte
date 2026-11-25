<script lang="ts">
  import { Check, Folder, FolderOpen } from '@lucide/svelte';
  import { errorDetail, type LanguagePair } from './ipc';
  import type { WorkbenchState } from './state.svelte';
  import { maxUnits, worldText, type WorldField, type WorldProposal, type WorldScan } from './worldCopy';
  import Window from './Window.svelte';

  let { wb, close }: { wb: WorkbenchState; close: () => void } = $props();
  type Operation = 'scan' | 'translate' | 'copy';
  type Row = { field: WorldField; value: string; hasSuggestion: boolean; checked: boolean };
  let scan = $state.raw<WorldScan | null>(null);
  let review = $state.raw<{ pair: LanguagePair; model: string | null; proposal: WorldProposal | null } | null>(null);
  let rows = $state<Row[]>([]);
  let busy = $state<Operation | null>(null);
  let problem = $state<string | null>(null);
  let output = $state<string | null>(null);
  let page = $state(0);
  const pageSize = 20;
  let t = $derived(worldText(wb.locale));
  let model = $derived(wb.settings?.translate_model ?? '');
  let selected = $derived(rows.filter((row) => row.checked && isEdited(row)));
  let pages = $derived(Math.ceil(rows.length / pageSize));
  let shown = $derived(rows.slice(page * pageSize, (page + 1) * pageSize));
  let unsupported = $derived(scan?.unsupported.reduce((sum, chunk) => sum + chunk.count, 0) ?? 0);
  let errorTitle = $derived(errorLabel(problem));

  function errorLabel(raw: string | null) {
    if (!raw) return wb.text.error;
    const code = raw.split(':', 1)[0] ?? '';
    if (code === 'world-pair') return wb.text.invalidPair;
    return Object.hasOwn(t, code) ? t[code as keyof typeof t] : wb.text.error;
  }

  async function perform(operation: Operation, action: () => Promise<void>) {
    if (busy) return;
    busy = operation;
    problem = null;
    try { await action(); }
    catch (error) {
      const detail = errorDetail(error);
      if (detail !== 'Cancelled by the user.') problem = detail;
    } finally { busy = null; }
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
    });
  }

  function openReview(world: WorldScan, pair: LanguagePair, model: string | null, proposal: WorldProposal | null) {
    const suggestions = new Map(proposal?.changes.map(({ id, text }) => [id, text]));
    rows = world.fields.map((field) => ({ field, value: suggestions.get(field.id) ?? '', hasSuggestion: suggestions.has(field.id), checked: false }));
    review = { pair, model, proposal };
    page = 0;
    output = null;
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
      if (destination) output = destination;
    });
  }
</script>

<Window title={wb.text.world} closeLabel={wb.text.close} {close} locked={busy !== null} width={780}>
  <div class="stack">
    <section class="record-card stack" aria-label={t.choose}>
      <div class="actions justify-between">
        {#if scan}<b class="truncate" title={scan.world}>{scan.world}</b>{:else}<span class="subtle">{wb.text.noFolder}</span>{/if}
        <button class="control" type="button" disabled={busy !== null} onclick={chooseWorld}><Folder size={16} strokeWidth={1.5} />{t.choose}</button>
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
      {/if}
      <p class="factline">{t.scope}</p>
    </section>

    {#if busy}
      <p class="factline" role="status">{busy === 'scan' ? t.scan : busy === 'translate' ? t.translating : t.copying}</p>
    {/if}
    {#if problem}
      <div class="record-card stack" role="alert">
        <p class="danger-text">{errorTitle}</p>
        <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{problem}</pre></details>
      </div>
    {/if}

    {#if scan?.fields.length && !review}
      <section class="record-card stack" aria-label={t.translate}>
        <div class="actions">
          <span class="mono" title={wb.text.sourceLocale}>{wb.pair.source}</span><span aria-hidden="true">→</span>
          <span class="mono" title={wb.text.targetLocale}>{wb.pair.target}</span>
          <span class="subtle">·</span><span class="mono" title={wb.text.translateModel}>{model || wb.text.noModel}</span>
        </div>
        {#if !wb.validPair}<p class="danger-text">{wb.text.invalidPair}</p>{/if}
        <p class="detail-text">{t.privacy} {wb.text.spendNotice}</p>
        <div class="actions justify-end">
          <button class="control" type="button" disabled={busy !== null} onclick={manualReview}>{t.manual}</button>
          <button class="control primary" type="button" disabled={busy !== null || !model || !wb.validPair} onclick={translate}>{t.translate}</button>
        </div>
      </section>
    {/if}

    {#if review && !output}
      <section class="stack" aria-label={wb.text.review} aria-busy={busy !== null}>
        <div class="actions justify-between">
          <h3 class="font-semibold">{wb.text.review}</h3>
          <span class="factline mono">{review.pair.source} → {review.pair.target}{#if review.model} · {review.model}{/if}</span>
        </div>
        <p class="factline">{t.review}</p>
        {#if review.proposal && !review.proposal.changes.length}
          <p class="warning-text" role="status">{t.noProposals}</p>
          {#if !rows.some(isEdited)}
            <div><button class="control" type="button" disabled={busy !== null || !model || !wb.validPair} onclick={translate}>{wb.text.retranslate}</button></div>
          {/if}
        {/if}
        {#if review.proposal?.provider_error}
          <details class="detail-text" role="status">
            <summary class="warning-text">{t.providerError}</summary>
            <pre class="raw-error mono">{review.proposal.provider_error}</pre>
          </details>
        {/if}
        <div class="actions justify-end">
          <button class="control quiet" type="button" disabled={busy !== null || !shown.some(isEdited)} onclick={selectPage}>{wb.text.selectShown}</button>
        </div>
        {#each shown as row (row.field.id)}
          {@const kind = t[row.field.kind]}
          <article class="record-card row stack">
            <div class="actions justify-between">
              <b>{kind}{#if row.field.part !== null} · {wb.number(row.field.part)}{/if}</b>
              <label class="check-label">
                <input type="checkbox" bind:checked={row.checked} disabled={busy !== null || !isEdited(row)} />
                {wb.text.selected}
              </label>
            </div>
            <p class="factline mono location">{row.field.id.split(':', 1)[0]}</p>
            <p class="source" lang={review.pair.source.replaceAll('_', '-')}>{row.field.source}</p>
            <label class="field-label">
              {wb.text.target}
              <textarea class="field" maxlength={maxUnits[row.field.kind]} rows={row.field.kind === 'book_page' || row.field.kind === 'display_text' ? 4 : 2}
                disabled={busy !== null} bind:value={row.value} oninput={() => (row.checked = false)} lang={review.pair.target.replaceAll('_', '-')}></textarea>
            </label>
            {#if review.proposal && !row.hasSuggestion}<p class="factline">{t.noProposal}</p>{/if}
          </article>
        {/each}
        {#if pages > 1}
          <nav class="actions justify-end" aria-label={wb.text.review}>
            <button class="control" type="button" disabled={busy !== null || page === 0} onclick={() => (page -= 1)}>{wb.text.previous}</button>
            <span class="factline" role="status">{wb.number(page + 1)} / {wb.number(pages)}</span>
            <button class="control" type="button" disabled={busy !== null || page + 1 === pages} onclick={() => (page += 1)}>{wb.text.next}</button>
          </nav>
        {/if}
      </section>
      <div class="actions justify-end">
        <span class="factline" role="status">{wb.text.selected} · {wb.number(selected.length)}</span>
        <button class="control primary" type="button" disabled={busy !== null || !selected.length} onclick={writeCopy}>
          <FolderOpen size={16} strokeWidth={1.5} />{t.destination}
        </button>
      </div>
    {/if}

    {#if output}
      <section class="record-card stack" role="status">
        <h3 class="actions font-semibold ok-text"><Check size={16} />{t.done}</h3>
        <code class="location mono">{output}</code>
      </section>
    {/if}
    <p class="detail-text">{t.local}</p>
  </div>
</Window>

<style>
  .location { overflow-wrap: anywhere; }
  .source { white-space: pre-wrap; overflow-wrap: anywhere; color: var(--fg); }
  .row textarea { resize: vertical; }
</style>
