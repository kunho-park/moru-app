<script lang="ts">
  import { Ban, Check, CircleAlert, Clock, MessageCircleQuestionMark, X } from '@lucide/svelte';
  import { chatCopy } from './chatCopy';
  import { cardDetail, cardLabel, type ToolCard, type ToolStatus } from './chatTools.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, card }: { wb: WorkbenchState; card: ToolCard } = $props();
  let t = $derived(chatCopy(wb.locale));
  let label = $derived(cardLabel(wb, card));
  let detail = $derived(cardDetail(wb, card));
  const statusWord = {
    running: 'statusRunning', done: 'statusDone', declined: 'statusDeclined', failed: 'statusFailed', refused: 'statusRefused',
    cancelled: 'statusCancelled',
  } as const satisfies Record<ToolStatus, keyof ReturnType<typeof chatCopy>>;
  let summary = $derived(card.stopped ? t[card.stopped === 'left' ? 'stoppedLeft' : 'stoppedPack'] : card.summary);
</script>

{#if card.question}
  <section class="tool-card question" aria-label={label}>
    <p class="ask"><MessageCircleQuestionMark size={15} strokeWidth={1.5} aria-hidden="true" /><span>{card.question.text}</span></p>
    {#if card.status === 'cancelled'}
      <p class="factline"><span>{t.statusCancelled}</span>{#if summary}<span>{summary}</span>{/if}</p>
    {:else if card.answer === undefined}
      <div class="actions">
        {#each card.question.choices as choice, i (i)}
          <button type="button" class="control" onclick={() => card.choose(choice)}>{choice}</button>
        {/each}
        <button type="button" class="control quiet" onclick={() => card.choose(null)}>{t.skip}</button>
      </div>
    {:else}
      <p class="factline"><span>{t.answer}</span><strong>{card.answer ?? t.skipped}</strong></p>
    {/if}
  </section>
{:else}
  <div class={['tool-card', card.status]}>
    <div class="line">
      {#if card.status === 'running'}<Clock aria-hidden="true" />
      {:else if card.status === 'done'}<Check class="ok-text" aria-hidden="true" />
      {:else if card.status === 'declined' || card.status === 'cancelled'}<X aria-hidden="true" />
      {:else if card.status === 'failed'}<CircleAlert class="danger-text" aria-hidden="true" />
      {:else}<Ban class="warning-text" aria-hidden="true" />{/if}
      <b>{label}</b>
      {#if detail}<span class="detail" title={detail}>{detail}</span>{/if}
      <span class="result" role={card.status === 'running' ? 'status' : undefined}>
        {t[statusWord[card.status]]}{#if summary}<span class="summary">{` · ${summary}`}</span>{/if}
      </span>
    </div>
    {#if card.error}
      <details class="detail-text">
        <summary>{wb.text.raw}</summary>
        <pre class="raw-error mono">{card.error}</pre>
      </details>
    {/if}
  </div>
{/if}

<style>
  .tool-card { display: grid; gap: 6px; padding: 6px 12px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); font-size: var(--text-xs); }
  .line { display: flex; align-items: center; gap: 8px; min-width: 0; min-height: 24px; }
  .line :global(svg) { flex: none; width: 14px; height: 14px; color: var(--fg-muted); }
  .line :global(svg.ok-text) { color: var(--sage); }
  .line :global(svg.danger-text) { color: var(--danger); }
  .line :global(svg.warning-text) { color: var(--warn); }
  b { flex: none; font-weight: 600; color: var(--fg); }
  .detail { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--fg-2); }
  .result { margin-inline-start: auto; flex: 0 1 auto; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--fg-muted); font-variant-numeric: tabular-nums; }
  .failed .result { color: var(--danger); }
  .refused .result { color: var(--warn); }
  .question { gap: 10px; padding: 10px 12px; }
  .ask { display: flex; align-items: flex-start; gap: 8px; color: var(--fg); font-size: var(--text-sm); line-height: var(--leading-body); white-space: pre-wrap; overflow-wrap: anywhere; }
  .ask :global(svg) { flex: none; margin-top: 3px; color: var(--cream); }
  .question .control { min-height: 36px; max-width: 100%; overflow-wrap: anywhere; }
  @container (max-width: 520px) {
    .line { flex-wrap: wrap; }
    .result { margin-inline-start: 22px; flex-basis: 100%; }
  }
</style>
