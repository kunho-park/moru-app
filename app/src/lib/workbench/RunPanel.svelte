<script lang="ts">
  import { Check, ChevronRight, Clock3, Pause, Play, Square } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import { flowCopy, stageLabel } from './flowCopy';
  import { partOf } from './flowProgress.svelte';
  import { laneCopy } from './laneCopy';
  import { settingsCopy } from './settingsCopy';
  import { type laneActivity, laneName, lanePage } from './laneFiles.svelte';
  import Notice from './Notice.svelte';
  import { isLocalProvider, isPlan, modelName } from './providers';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { pace, reopens, roughSeconds } from './runFigures';
  import { accountCause } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';
  import Stepper from './Stepper.svelte';
  import { askingFiles } from './termDesk';
  import { termCopy } from './termCopy';
  import { limits } from './translationDefaults';
  import { workerCopy } from './workerCopy';

  let { wb, activity, log = false }: { wb: WorkbenchState; activity: ReturnType<typeof laneActivity>; log?: boolean } = $props();
  const panelId = $props.id();
  let active = $derived(activity.active);
  let pendingPage = $state(0);
  let donePage = $state(0);
  let lanes = $derived(laneCopy(wb.locale));
  let text = $derived(workerCopy(wb.locale));
  let run = $derived(wb.run);
  let job = $derived(wb.job);
  let model = $derived(job?.model ?? wb.settings?.translate_model ?? '');
  let local = $derived(isLocalProvider(model.split('/', 1)[0] ?? ''));
  const facts = selectedModelFacts(untrack(() => wb.client), () => model && !local ? [model] : []);
  let modelLabel = $derived(model ? modelName(model, facts.find(model)) : wb.text.noModel);
  let pause = $derived(run ? run.pause : job?.pause);
  let prep = $derived(run?.preparing);
  let current = $derived(run !== null && run === wb.live && run.ended === null);
  let statusLabel = $derived(run?.signal === 'cancel' ? text.stopping : run?.signal === 'pause' ? text.pausing
    : run?.error ? wb.text.failed : pause ? wb.text.paused
    // Calls wait for budget room: a small job near its cap goes slower. Slow mode's
    // next submission waits out a throttled or unreachable provider.
    : current && run?.budgetWait ? text.budgetWait : current && run?.submitWait != null ? text.submitWait
    : prep ? text[prep.phase]
    : current ? (run?.total != null ? wb.text.running : wb.text.starting)
    : job ? wb.text[wb.jobStatus(job)] : wb.text.starting);
  let mainDone = $derived(prep ? prep.done : run?.done);
  let mainTotal = $derived(prep ? prep.total : run?.total);
  let countsStrings = $derived(!prep || prep.phase === 'classify' || prep.phase === 'validate');
  const clock = createSubscriber(update => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });
  // Ticks while the run is live or a provider limit counts down.
  let now = $derived.by(() => {
    if (!log && ((current && run?.started != null) || (pause?.resume_at_ms ?? 0) > Date.now())) clock();
    return Date.now();
  });
  let figures = $derived(run && current && !pause && !prep ? pace(run.paceFrom, run.done, run.total, now) : null);
  let rowsLeft = $derived(run && !current && run.total != null && (job?.state === 'paused' || job?.state === 'running') ? run.total - run.done : 0);
  // The live run takes a new ceiling; a paused one shows the one its resume uses.
  let resumable = $derived(!current && (job?.state === 'paused' || job?.state === 'running'));
  let steerable = $derived(Boolean(current && run?.canInterrupt && run.controlId && !run.signal));
  let pending = $derived(lanePage(log ? undefined : run?.files.pending, active, pendingPage));
  let done = $derived(lanePage(log ? undefined : run?.files.complete, active, donePage));
  let last = $derived(activity.replies);
  // Lanes waiting on the term agent; a question can only be answered while the run goes on.
  let asking = $derived(current && run ? askingFiles(run.terms) : null);
  let termText = $derived(termCopy(wb.locale));

  /** Scroll `target` into view inside its own pane; the window never moves. */
  function reveal(target: Element, block: 'start' | 'nearest') {
    const pane = target.closest('.pane-scroll');
    for (let box = target.parentElement; box; box = box.parentElement) {
      if (box.scrollHeight > box.clientHeight) {
        const top = target.getBoundingClientRect().top - box.getBoundingClientRect().top - box.clientTop;
        const below = top + target.getBoundingClientRect().height - box.clientHeight;
        box.scrollTop += block === 'start' || top < 0 ? top : Math.max(0, below);
      }
      if (box === pane) break;
    }
  }

  async function turnPage(complete: boolean, next: number) {
    if (complete) donePage = next;
    else pendingPage = next;
    await tick();
    const heading = document.getElementById(`${panelId}-${complete ? 'done' : 'pending'}`);
    if (!heading) return;
    heading.focus({ preventScroll: true });
    reveal(heading, 'start');
  }

  async function showReply(id: number) {
    const workers = run?.workers;
    if (!workers) return;
    if (workers.selected !== id) workers.select(id);
    // The reply opens in the conversation; a drawer over it would hide it.
    if (wb.narrow && !wb.inspectorCollapsed && wb.pane !== 'review') wb.toggleInspector();
    await tick();
    const target = document.querySelector<HTMLButtonElement>(`[data-worker-request="${id}"]`);
    if (!target) return;
    for (let ancestor = target.parentElement; ancestor; ancestor = ancestor.parentElement) {
      if (ancestor instanceof HTMLDetailsElement) ancestor.open = true;
    }
    target.focus({ preventScroll: true });
    reveal(target, 'nearest');
  }

  /** How long slow mode's oldest batch has been out, as h:mm. */
  function waited(since: number | null): string {
    const minutes = since == null ? 0 : Math.max(0, Math.floor((now - since) / 60_000));
    return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}`;
  }
</script>

{#snippet cost(spent: number)}
  {#if local}<span>{wb.text.localCost}</span>{:else}<span>{wb.text.apiCost} <strong>{job?.api_price_known ? wb.money(spent) : '—'}</strong></span>{/if}
{/snippet}

{#snippet reopen(at: number)}
  {@const when = reopens(at, now, wb.locale)}
  <time datetime={new Date(at).toISOString()}>{'at' in when ? when.at : when.in ? lanes.in.replace('{time}', wb.elapsed(when.in)) : lanes.now}</time>
{/snippet}

{#snippet pauseDetails()}
  {#if pause && pause.reason !== 'user'}
    {@const refusal = accountCause(wb.text, pause.detail)}
    <div class="pause">
      <strong>{wb.text[pause.reason]}</strong>
      {#if refusal}<p>{refusal}</p>{/if}
      {#if pause.resume_at_ms}<p>{wb.text.availableAt} · {@render reopen(pause.resume_at_ms)}</p>{/if}
      {#if pause.reason === 'budget' && job?.budget}
        {@const budget = job.budget}
        <p class="factline budget-figures">
          {#if budget.priced_only}<span>{wb.text.pricedOnly}</span>{/if}
          <strong><span class="amount">{wb.money(job.usage.cost)}</span> / <span class="amount">{wb.money(budget.cap_usd)}</span></strong>
          {#if budget.left_rows != null}<span>{wb.text.budgetLeft.replace('{n}', wb.number(budget.left_rows))}</span>{/if}
          {#if budget.left_usd}<span>≈ <span class="amount">{wb.money(budget.left_usd[0])}</span> – <span class="amount">{wb.money(budget.left_usd[1])}</span></span>{/if}
        </p>
      {/if}
      {#if job && isPlan(job.model) && pause.reason === 'quota'}
        <button type="button" class="control mt-2" onclick={() => wb.manageChatGptUsage()}>{wb.text.chatGptManage}</button>
      {/if}
      {#if pause.detail && !refusal}<details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{pause.detail}</pre></details>{/if}
    </div>
  {/if}
{/snippet}

{#if log}
  {#if run && (run.usage || run.workers.active || run.files.size)}
    <p class="factline log-figures">
      {#if run.usage}
        <span>{wb.text.calls} <strong>{wb.number(run.usage.calls)}</strong></span>
        <span>{wb.text.tokens} <strong>{wb.number(run.usage.input + run.usage.output)}</strong></span>
        {@render cost(run.usage.cost)}
      {/if}
      {#if run.workers.active}<span>{wb.text.activeBatches} <strong>{wb.number(run.workers.active)}</strong></span>{/if}
      {#if run.files.size}<span>{lanes.reported} <strong>{wb.number(run.files.size)}</strong></span>{/if}
    </p>
  {/if}
  {#if run?.log.length}
    <ol class="event-list">
      {#each run.log as { sequence, time, message } (sequence)}
        <li>
          <time class="mono subtle" datetime={new Date(time).toISOString()}>{wb.time(time)}</time>
          <div class="min-w-0">
            {#if message.event === 'progress'}
              <strong title={message.file}>{laneName(message.file, wb.locale)}</strong>
              <p class="mono subtle">{wb.number(message.done)} / {wb.number(message.total)}</p>
            {:else}
              <strong>{message.event === 'preparing' ? text[message.phase] : wb.text[message.event]}</strong>
            {/if}
            {#if message.event === 'preparing' && message.done != null}
              <p class="mono subtle">{wb.number(message.done)}{message.total != null ? ` / ${wb.number(message.total)}` : ''}</p>
            {:else if message.event === 'named'}
              <p class="factline">{message.source} → {message.target}</p>
            {:else if message.event === 'plan'}
              <p class="factline">{wb.text.strings} {wb.number(message.total)} · {wb.text.settled} {wb.number(message.settled)}</p>
            {:else if message.event === 'batch_started'}
              <p class="mono subtle">#{message.request_id} · {laneName(message.file, wb.locale)} · {wb.number(message.entries)}</p>
            {:else if message.event === 'batch_finished'}
              <p class="mono subtle">#{message.request_id}</p>
            {:else if message.event === 'entry_failed'}
              <p class="mono danger-text">{message.key}</p>
              <p class="mono subtle">{message.file}</p>
            {:else if message.event === 'usage'}
              <p class="factline"><span>{wb.text.calls} {wb.number(message.usage.calls)}</span>{@render cost(message.usage.cost)}</p>
            {:else if message.event === 'paused' && message.reason !== 'user'}
              <p class="warning-text">{wb.text[message.reason]}</p>
            {/if}
          </div>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="text-xs subtle empty">{wb.text.noEvents}</p>
  {/if}
{:else if run}
  <section class="summary" aria-label={text.progress}>
    <h2 class={['state', { 'sr-only': current && !prep && !run.signal && !run.budgetWait && run.submitWait == null && mainTotal != null && mainTotal > 0 }]} role="status">{statusLabel}</h2>
    <div class="summary-head">
      {#if mainDone != null && mainTotal != null && mainTotal > 0}
        <strong class="percentage">{wb.number(Math.floor(100 * mainDone / mainTotal))} %</strong>
      {/if}
      {#if mainDone != null && (prep || mainTotal != null)}
        <span class="count" title={prep ? text[prep.phase] : wb.text.settled}>
          {wb.number(mainDone)}{mainTotal != null ? ` / ${wb.number(mainTotal)}` : ''}{countsStrings ? ` ${wb.text.strings}` : ''}
        </span>
      {/if}
      {#if current && run.canInterrupt}
        <div class="run-controls">
          <button type="button" class="control" disabled={run.signal !== null} onclick={() => wb.signal(wb.liveId, 'pause')}>
            <Pause size={13} strokeWidth={1.5} />{run.signal === 'pause' ? text.pausing : wb.text.pause}
          </button>
          <button type="button" class="control" aria-label={wb.text.cancelJob} title={wb.text.cancelJob} disabled={run.signal === 'cancel'}
            onclick={() => wb.open('cancel', wb.liveId)}>
            <Square size={12} strokeWidth={1.5} />{run.signal === 'cancel' ? text.stopping : lanes.stop}
          </button>
        </div>
      {:else if !current && wb.canResume()}
        <button type="button" class="control resume" onclick={() => wb.doCommand('resume')}>
          <Play size={13} strokeWidth={1.5} />{wb.text.resume}
        </button>
      {/if}
    </div>
    {#if mainDone != null && mainTotal != null && mainTotal > 0}
      <progress class="run-meter" value={mainDone} max={mainTotal} aria-label={prep ? text[prep.phase] : wb.text.settled}></progress>
    {/if}
    <p class="numbers">
      {#if run.started != null}<span>{wb.text.elapsed} {wb.elapsed(Math.max(0, Math.floor(((run.ended ?? now) - run.started) / 1000)))}</span>{/if}
      {#if prep && run.total !== null}<span>{wb.text.settled} {wb.number(run.done)} / {wb.number(run.total)}</span>{/if}
      {#if figures?.left != null}<span>{lanes.remaining.replace('{time}', wb.elapsed(roughSeconds(figures.left)))}</span>{/if}
      {#if figures}<span>{lanes.perMinute.replace('{n}', wb.number(Math.round(figures.perMinute)))}</span>{/if}
      {#if run.ceiling != null && (current || resumable)}
        <span class="ceiling">{lanes.concurrent.replace('{n}', wb.number(current ? run.workers.active : 0))}
          <Stepper value={run.ceiling} min={limits.max_concurrent[0]} max={limits.max_concurrent[1]} label={lanes.ceiling}
            less={lanes.fewer} more={lanes.more} disabled={!steerable} onchange={(limit) => void run?.setCeiling(wb.client, limit)} /></span>
      {/if}
      {#if rowsLeft > 0}<span>{lanes.leftRows.replace('{n}', wb.number(rowsLeft))}</span>{/if}
      {#if job?.slow}<span>{settingsCopy[wb.locale].slow}</span>{/if}
      {#if run.remote && current}<span>{lanes.remoteBatches.replace('{n}', wb.number(run.remote.batches)).replace('{time}', waited(run.remote.since))}</span>{/if}
      {#if run.submitWait != null && current}<span>{text.submitWait} · {@render reopen(run.submitWait)}</span>{/if}
    </p>
    {#if run.ceilingError}
      <Notice text={wb.text} notice={{ title: 'error', cause: lanes.ceilingError, detail: run.ceilingError }} dismiss={() => { if (run) run.ceilingError = null; }} />
    {/if}
    {#each Object.entries(run.switched) as [role, to] (role)}
      <p class="switched" role="status" title={to}>{role === 'terms' ? `${wb.text.terms_model} · ` : ''}{wb.text.model_switched} · <strong>{modelName(to)}</strong></p>
    {/each}
    {@render pauseDetails()}
  </section>
  {#if active.size || done.count || pending.count}
    <section aria-label={wb.text.fileProgress}>
      {#if active.size}
        <h3 class="group-heading"><span>{lanes.working} {wb.number(active.size)}</span>{#if job}<span class="min-w-0 truncate" title={job.model}>{modelLabel}</span>{/if}</h3>
        {#each active as [path, requests] (path)}
          {@const file = run.files.get(path)}
          {@const previous = last.get(path)}
          {@const asks = asking?.has(path) ?? false}
          <div class="lane" role="group" aria-label={`${laneName(path, wb.locale)}${asks ? ` · ${termText.asking}` : ''}`}>
            <div class="lane-heading">
              <i class="dot"></i><strong title={path}>{laneName(path, wb.locale)}</strong>
              {#if asks}<span class="asking">{termText.asking}</span>{/if}
              {#if file}<span>{wb.number(file.done)} <em>/ {wb.number(file.total)}</em></span>{/if}
            </div>
            <span class="path-tail lane-path mono" title={path}><bdi>{path}</bdi></span>
            {#if file && file.total > 0}<progress class="run-meter" max={file.total} value={file.done} aria-label={laneName(path, wb.locale)}></progress>{/if}
            {#each requests as row (row.task.request_id)}
              <button type="button" class="request-link" title={lanes.replies} onclick={() => showReply(row.task.request_id)}>
                <span>{stageLabel(partOf(row.task.stage), flowCopy(wb.locale))} · {text.request} #{wb.number(row.task.request_id)}</span>
                <span>{wb.text.elapsed} {wb.elapsed(Math.max(0, Math.floor((now - row.started) / 1000)))} <ChevronRight size={12} /></span>
              </button>
            {/each}
            {#if previous?.status === 'success' && previous.ended != null && previous.ended - previous.started >= 1000}
              <small>{lanes.perMinute.replace('{n}', wb.number(Math.round(previous.task.entries * 60000 / (previous.ended - previous.started))))}</small>
            {/if}
          </div>
        {/each}
      {/if}
      {@render fileRows(done, true)}
      {@render fileRows(pending, false)}
    </section>
  {/if}
{:else if wb.job}
  <div class="stack">
    <p class="factline"><strong>{wb.text[wb.jobStatus(wb.job)]}</strong><time datetime={new Date(wb.job.updated_ms).toISOString()}>{wb.date(wb.job.updated_ms)}</time></p>
    <p class="text-xs subtle" title={wb.job.model}>{modelLabel}</p>
    {#if wb.job.usage.calls}
      <p class="factline">
        <span>{wb.text.calls} <strong>{wb.number(wb.job.usage.calls)}</strong></span>
        <span>{wb.text.tokens} <strong>{wb.number(wb.job.usage.input + wb.job.usage.output)}</strong></span>
        {@render cost(wb.job.usage.cost)}
      </p>
    {/if}
    {@render pauseDetails()}
    {#if wb.canResume()}
      <div><button type="button" class="control" onclick={() => wb.doCommand('resume')}>{wb.text.resume}</button></div>
    {/if}
  </div>
{:else if wb.folder}
  <div class="stack">
    <h2 class="state">{text.preflight}</h2>
    <dl class="setup-facts">
      <div><dt>{wb.text.folder}</dt><dd class="name-original" title={wb.folder}>{wb.folderName}</dd></div>
      {#if wb.validPair}
        <div><dt>{wb.text.sourceLocale} → {wb.text.targetLocale}</dt><dd>{wb.languagePair(wb.pair)}</dd></div>
      {/if}
      <div><dt>{wb.text.translateModel}</dt><dd title={model || undefined}>{modelLabel}</dd></div>
    </dl>
    {#if wb.scanning}
      <p class="factline" role="status">{wb.text.scanning}</p>
    {:else if wb.checked}
      <dl class="metrics scan-counts">
        <div><dt>{wb.text.files}</dt><dd>{wb.number(wb.checked.files)}</dd></div>
        <div><dt>{wb.text.strings}</dt><dd>{wb.number(wb.checked.entries)}</dd></div>
        <div><dt>{text.reusable}</dt><dd>{wb.number(wb.checked.existing)}</dd></div>
      </dl>
    {/if}
  </div>
{:else}
  <p class="text-xs subtle empty">{wb.text.noJob}</p>
{/if}

{#snippet fileRows(group: ReturnType<typeof lanePage>, complete: boolean)}
  {#if group.count && run}
    <h3 class="group-heading" id={`${panelId}-${complete ? 'done' : 'pending'}`} tabindex="-1">{complete ? lanes.done : current ? lanes.queued : lanes.left} {wb.number(group.count)}</h3>
    <ul>
      {#each group.visible as path (path)}
        {@const file = run.files.get(path)}
        {@const reply = last.get(path)}
        <li class="compact-row">
          {#if complete}<Check size={13} strokeWidth={1.5} class="ok-text" />{:else}<Clock3 size={13} strokeWidth={1.5} />{/if}
          {#if reply}
            <button type="button" class="file-name" title={`${path} · ${lanes.replies}`} onclick={() => showReply(reply.task.request_id)}><bdi>{laneName(path, wb.locale)}</bdi><ChevronRight size={12} /></button>
          {:else}
            <span class="file-name" title={path}><bdi>{laneName(path, wb.locale)}</bdi></span>
          {/if}
          <span class="path-tail row-path mono" title={path}><bdi>{path}</bdi></span>
          {#if file}<span class="compact-count">{wb.number(file.done)} / {wb.number(file.total)}</span>{/if}
        </li>
      {/each}
    </ul>
    {#if group.pages > 1}
      <div class="paging">
        <button type="button" class="control quiet" disabled={!group.page} onclick={() => turnPage(complete, group.page - 1)}>{wb.text.previous}</button>
        <span aria-live="polite">{wb.number(group.page + 1)} / {wb.number(group.pages)}</span>
        <button type="button" class="control quiet" disabled={group.page + 1 >= group.pages} onclick={() => turnPage(complete, group.page + 1)}>{wb.text.next}</button>
      </div>
    {/if}
  {/if}
{/snippet}

<style>
  .setup-facts { display: grid; gap: 10px; min-width: 0; }
  .setup-facts dt { color: var(--fg-subtle); font-size: var(--text-2xs); }
  .setup-facts dd { color: var(--fg-2); overflow-wrap: anywhere; }
  .scan-counts { padding-top: 12px; border-top: 1px solid var(--line); }
  .event-list { display: grid; gap: 6px; }
  .event-list li { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px; padding-bottom: 6px; border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .stack, .event-list, .empty { padding: 14px 16px; }
  .log-figures { padding: 12px 16px; border-bottom: 1px solid var(--line); }
  .event-list { overflow-wrap: anywhere; }
  .summary { display: grid; gap: 6px; padding: 12px 16px 14px; border-bottom: 1px solid var(--line); }
  .state { font-weight: 600; color: var(--fg-2); }
  .summary-head, .lane-heading, .compact-row, .request-link, .file-name, .paging { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .summary-head { flex-wrap: wrap; }
  .percentage { font-size: var(--text-lg); font-weight: 650; line-height: var(--leading-tight); }
  .count, .compact-count { color: var(--fg-muted); font-size: var(--text-xs); }
  .run-controls, .resume { margin-inline-start: auto; }
  .run-controls { display: inline-flex; gap: 4px; }
  .summary .control, .paging .control { min-height: 28px; padding: 2px 7px; font-size: var(--text-xs); }
  .run-meter { width: 100%; height: 4px; }
  .numbers { display: flex; flex-wrap: wrap; align-items: center; gap: 2px 8px; font-variant-numeric: tabular-nums; }
  .ceiling { display: inline-flex; align-items: center; gap: 6px; }
  .numbers, .group-heading, .lane small, .request-link, .paging, .metrics dt { color: var(--fg-muted); font-size: var(--text-xs); }
  .numbers span + span::before { content: '·'; margin-inline-end: 6px; }
  .metrics { display: grid; grid-template-columns: repeat(auto-fit,minmax(78px,1fr)); gap: 8px; }
  .pause { padding-inline-start: 8px; border-inline-start: 2px solid var(--warn); color: var(--warn); font-size: var(--text-xs); }
  /* An amount never breaks; the figures wrap between amounts. */
  .amount { white-space: nowrap; }
  .switched { padding-inline-start: 8px; border-inline-start: 2px solid var(--info); color: var(--fg-2); font-size: var(--text-xs); overflow-wrap: anywhere; }
  .group-heading { padding: 12px 16px 4px; display: flex; align-items: baseline; justify-content: space-between; gap: 8px; }
  .group-heading > span:first-child { flex: none; }
  .lane-heading strong, .file-name bdi { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .lane, .compact-row { border-bottom: 1px solid var(--line-soft); }
  .lane { padding: 10px 16px 11px 32px; display: grid; gap: 5px; }
  .lane-heading { margin-inline-start: -16px; }
  .lane-heading strong { font-weight: 600; }
  .lane-heading span, .compact-count { margin-inline-start: auto; flex: none; font-variant-numeric: tabular-nums; }
  .lane-heading em { color: var(--fg-subtle); font-style: normal; }
  .dot { flex: none; width: 8px; height: 8px; border-radius: 50%; background: var(--tone-1); }
  .lane-heading .asking { margin-inline-start: 0; padding: 0 5px; border-radius: var(--radius-control); color: var(--info); background: var(--info-soft); font-size: var(--text-2xs); }
  .lane:nth-of-type(3n + 2) .dot { background: var(--tone-2); }
  .lane:nth-of-type(3n) .dot { background: var(--tone-3); }
  .lane-path { color: var(--fg-muted); font-size: var(--text-xs); }
  .request-link { justify-content: space-between; gap: 4px; text-align: start; }
  .request-link > span:last-child { display: inline-flex; align-items: center; gap: 4px; }
  .request-link:hover, button.file-name:hover { color: var(--fg); text-decoration: underline; }
  .compact-row { padding: 7px 16px; color: var(--fg-2); }
  .compact-row :global(svg) { flex: none; }
  .file-name { text-align: start; gap: 3px; max-width: 50%; }
  .row-path { flex: 1; color: var(--fg-subtle); font-size: var(--text-2xs); }
  .paging { padding: 4px 12px; justify-content: flex-end; }
</style>
