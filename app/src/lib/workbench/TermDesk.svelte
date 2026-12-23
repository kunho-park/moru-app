<script lang="ts">
  import { ArrowRight, BookA, BookCheck, Check, GitFork, Reply, ScanSearch } from '@lucide/svelte';
  import { fmt } from './flowCopy';
  import type { TermMessage } from './ipc';
  import type { WorkbenchState } from './state.svelte';
  import { termCopy } from './termCopy';
  import { candidateTargets, recentTurns, recipient, speaker, type TermParty } from './termDesk';
  import type { TermRecord } from './termRecord.svelte';
  import { workerCopy } from './workerCopy';

  let { wb, record }: { wb: WorkbenchState; record: TermRecord } = $props();
  const page = 200;
  let text = $derived(termCopy(wb.locale));
  let phases = $derived(workerCopy(wb.locale));
  let thread = $derived(record.thread);
  let limit = $state(page);
  let recent = $derived(recentTurns(thread.turns, limit));
  let waiting = $derived(new Set(record.waiting.map(question => question.id)));
  let curating = $derived(record.live && record.run?.preparing?.phase === 'terms' ? record.run.preparing : null);
  let root = $state<HTMLElement>();
  let pane = $derived(root?.closest<HTMLElement>('.pane-scroll') ?? null);
  // Newest at the bottom: new messages and a resized panel scroll only a reader who is already there.
  let pinned = true;
  function follow() {
    if (pinned && pane) pane.scrollTop = pane.scrollHeight;
  }
  $effect(() => {
    const box = pane;
    if (!box) return;
    const track = () => { pinned = box.scrollHeight - box.scrollTop - box.clientHeight < 32; };
    const resized = new ResizeObserver(follow);
    box.addEventListener('scroll', track, { passive: true });
    resized.observe(box);
    return () => {
      box.removeEventListener('scroll', track);
      resized.disconnect();
    };
  });
  $effect(() => {
    void record.messages.at(-1);
    void curating;
    follow();
  });
  // One lookup per batch of questions: the batch lands, then moru.gg is asked.
  $effect(() => {
    void thread.questions;
    const timer = setTimeout(() => void record.lookUp(), 1500);
    return () => clearTimeout(timer);
  });
</script>

{#snippet party(who: TermParty)}
  <strong title={who.file ?? undefined}>{who.name}</strong>{#if who.request !== null}<span class="ref mono">#{wb.number(who.request)}</span>{/if}
{/snippet}

{#snippet question(message: TermMessage)}
  {@const settled = thread.answers.get(message.id)}
  {@const status = settled ? 'answered' : waiting.has(message.id) ? 'waiting' : 'unanswered'}
  {@const found = candidateTargets(record.candidates.get(message.term.trim().toLowerCase()))}
  <div class="message" data-status={status}>
    <p class="line">
      <bdi class="term">{message.term}</bdi>
      {#if message.reason}<span class="reason">{text[message.reason]}</span>{/if}
      <span class="meta">{fmt(text.rows, { n: wb.number(message.rows) })}</span>
      <span class="status">{#if settled}<Check size={12} aria-hidden="true" />{/if}{text[status]}</span>
    </p>
    {#if message.renderings?.length}
      <ul class="chips" aria-label={text.renderings}>
        {#each message.renderings as rendering, index (index)}
          <li class={{ chosen: settled?.decided === rendering }}><bdi>{rendering}</bdi></li>
        {/each}
      </ul>
    {/if}
    {#if found.length}
      <p class="evidence">
        <span>{text.candidates.replace('{n}', wb.number(found.length))}</span>
        {#each found as target, index (index)}<bdi>{target}</bdi>{/each}
      </p>
    {/if}
  </div>
{/snippet}

{#snippet answer(message: TermMessage)}
  {@const to = recipient(message, thread, text, wb.locale)}
  <div class="message">
    <p class="line">
      <bdi class="term">{message.term}</bdi>
      <ArrowRight size={12} aria-hidden="true" /><span class="sr-only">→</span>
      {#if message.decided != null}<bdi class="decided">{message.decided}</bdi>{:else}<span class="keep">{text.keepSource}</span>{/if}
    </p>
    <p class="facts">
      <span class="back" title={to.file ?? undefined}><Reply size={12} aria-hidden="true" /><span class="sr-only">→</span>{[to.name, to.request === null ? '' : `#${wb.number(to.request)}`].filter(Boolean).join(' ')}</span>
      <span>{text.ledger.replace('{n}', wb.number(message.ledger))}</span>
      <span>{fmt(text.rows, { n: wb.number(message.rows) })}</span>
    </p>
  </div>
{/snippet}

{#snippet curation(message: TermMessage)}
  <div class="message">
    <p class="line"><strong class="decided">{text.curated.replace('{n}', wb.number(message.rows))}</strong></p>
    <p class="facts"><span>{text.ledger.replace('{n}', wb.number(message.ledger))}</span></p>
  </div>
{/snippet}

<section class="term-desk" bind:this={root} aria-label={text.conversation}>
  {#if record.messages.length}
    <header class="summary">
      <p class="facts">
        {#if thread.ledger}<span><BookCheck size={13} strokeWidth={1.5} aria-hidden="true" />{text.ledger.replace('{n}', wb.number(thread.ledger))}</span>{/if}
        <span>{text.questions} <strong>{wb.number(thread.questions)}</strong></span>
        <span>{text.answers} <strong>{wb.number(thread.replies)}</strong></span>
        {#if record.waiting.length}<span class="waiting">{text.waiting} <strong>{wb.number(record.waiting.length)}</strong></span>{/if}
        {#if record.unanswered}<span class="warning-text">{text.unanswered} <strong>{wb.number(record.unanswered)}</strong></span>{/if}
      </p>
    </header>
  {/if}
  {#if record.state === 'error'}
    <div class="problem" role="alert">
      <p class="danger-text">{text.error}</p>
      {#if record.problem}<details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{record.problem}</pre></details>{/if}
      <div><button type="button" class="control" onclick={() => record.load()}>{wb.text.retry}</button></div>
    </div>
  {/if}
  {#if recent.shown.length}
    {#if recent.hidden}
      <div class="earlier"><button type="button" class="control quiet" onclick={() => (limit += page)}>{text.earlier} · {wb.number(recent.hidden)}</button></div>
    {/if}
    <ol class="chat">
      {#each recent.shown as turn (turn.key)}
        <li class="turn" data-from={turn.from.kind}>
          <p class="byline">
            {#if turn.from.kind === 'lane'}<GitFork size={13} strokeWidth={1.5} aria-hidden="true" />
            {:else if turn.from.kind === 'checker'}<ScanSearch size={13} strokeWidth={1.5} aria-hidden="true" />
            {:else}<BookA size={13} strokeWidth={1.5} aria-hidden="true" />{/if}
            {@render party(speaker(turn.from, text, wb.locale))}
            {#if turn.kind !== 'answer'}
              <span class="to"><ArrowRight size={12} aria-hidden="true" /><span class="sr-only">→</span>{turn.kind === 'question' ? text.agent : text.channel}</span>
            {/if}
            <time datetime={new Date(turn.at).toISOString()} title={wb.date(turn.at)}>{wb.time(turn.at)}</time>
          </p>
          <div class="bubble">
            {#each turn.messages as message (message.id)}
              {#if message.kind === 'question'}{@render question(message)}
              {:else if message.kind === 'answer'}{@render answer(message)}
              {:else}{@render curation(message)}{/if}
            {/each}
          </div>
        </li>
      {/each}
    </ol>
  {:else if !curating && record.state !== 'error'}
    <p class="empty">{record.state === 'loading' ? text.loading : record.live ? text.quiet : text.empty}</p>
  {/if}
  {#if curating}
    <div class="working">
      <p class="byline">
        <BookA size={13} strokeWidth={1.5} aria-hidden="true" /><strong>{text.agent}</strong><span role="status">{phases.terms}</span>
        {#if curating.done != null && curating.total}<span class="count">{wb.number(curating.done)} / {wb.number(curating.total)}</span>{/if}
      </p>
      {#if curating.total}<progress class="run-meter" value={curating.done ?? 0} max={curating.total} aria-label={phases.terms}></progress>{/if}
    </div>
  {/if}
</section>

<style>
  .term-desk { display: grid; align-content: start; min-width: 0; }
  .summary { position: sticky; top: 0; z-index: 1; padding: 10px 16px; border-bottom: 1px solid var(--line); background: var(--surface); }
  .facts { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; color: var(--fg-muted); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
  .facts > span { display: inline-flex; align-items: center; gap: 4px; min-width: 0; }
  .facts > span + span::before { content: '·'; margin-inline-end: 4px; color: var(--fg-subtle); }
  .facts strong { color: var(--fg); font-weight: 600; }
  .facts .waiting, .facts .waiting strong { color: var(--info); }
  .facts .warning-text strong { color: var(--warn); }
  .back { overflow-wrap: anywhere; color: var(--fg-2); }
  .back :global(svg) { flex: none; color: var(--fg-subtle); }
  .problem { display: grid; gap: 8px; padding: 12px 16px; border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .earlier { display: flex; justify-content: center; padding: 10px 16px 0; }
  .earlier .control { min-height: 28px; font-size: var(--text-xs); }
  .chat { display: grid; gap: 14px; padding: 14px 16px 16px; }
  .turn { display: grid; gap: 5px; min-width: 0; }
  .byline { display: flex; align-items: center; gap: 6px; min-width: 0; color: var(--fg-muted); font-size: var(--text-xs); }
  .byline :global(svg) { flex: none; color: var(--fg-subtle); }
  .byline strong { min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; color: var(--fg-2); font-weight: 600; }
  .ref { flex: none; color: var(--fg-subtle); font-size: var(--text-2xs); }
  .to { flex: none; display: inline-flex; align-items: center; gap: 4px; }
  .byline time, .count { flex: none; margin-inline-start: auto; color: var(--fg-subtle); font-size: var(--text-2xs); font-variant-numeric: tabular-nums; }
  .bubble { display: grid; min-width: 0; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--bg); }
  [data-from='terms'] .bubble { background: var(--cream-soft); }
  .message { display: grid; gap: 6px; min-width: 0; padding: 8px 10px; }
  .message + .message { border-top: 1px solid var(--line-soft); }
  .line { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; min-width: 0; }
  .line :global(svg) { flex: none; color: var(--fg-subtle); }
  .term, .decided { min-width: 0; overflow-wrap: anywhere; font-weight: 600; }
  .term { color: var(--fg); }
  .decided { color: var(--cream); }
  .keep { color: var(--fg-2); font-size: var(--text-xs); }
  .reason { color: var(--warn); font-size: var(--text-xs); }
  .meta, .status { color: var(--fg-muted); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
  .status { display: inline-flex; align-items: center; gap: 3px; margin-inline-start: auto; }
  [data-status='answered'] .status { color: var(--ok); }
  [data-status='waiting'] .status { color: var(--info); }
  [data-status='unanswered'] .status { color: var(--warn); }
  .chips { display: flex; flex-wrap: wrap; gap: 4px; }
  .chips li { max-width: 100%; padding: 1px 7px; border: 1px solid var(--line); border-radius: var(--radius-control); color: var(--fg-2); font-size: var(--text-xs); overflow-wrap: anywhere; }
  .chips .chosen { border-color: var(--cream); color: var(--fg); background: var(--cream-soft); }
  .evidence { display: flex; flex-wrap: wrap; align-items: baseline; gap: 2px 8px; min-width: 0; color: var(--fg-muted); font-size: var(--text-xs); }
  .evidence bdi { min-width: 0; overflow-wrap: anywhere; color: var(--fg-2); }
  .evidence > * + *::before { content: '·'; margin-inline-end: 4px; color: var(--fg-subtle); }
  .working { display: grid; gap: 6px; margin: 0 16px 16px; padding: 8px 10px; border: 1px dashed var(--line-strong); border-radius: var(--radius-card); }
  .term-desk > .working:first-child { margin-top: 14px; }
  .empty { padding: 14px 16px; color: var(--fg-subtle); font-size: var(--text-xs); }
</style>
