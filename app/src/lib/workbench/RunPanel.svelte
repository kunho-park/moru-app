<script lang="ts">
  import { Pause, Play, Square } from '@lucide/svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import { languagePair, type WorkbenchState } from './state.svelte';
  import { workerCopy } from './workerCopy';

  let { wb, log = false }: { wb: WorkbenchState; log?: boolean } = $props();
  let fileLimit = $state(60);
  let text = $derived(workerCopy(wb.locale));
  let run = $derived(wb.run);
  let job = $derived(wb.job);
  let pause = $derived(run?.pause ?? job?.pause);
  const clock = createSubscriber(update => {
    const timer = setInterval(update, 1000);
    return () => clearInterval(timer);
  });
  let elapsed = $derived.by(() => {
    if (run?.started == null) return null;
    if (run.ended === null) clock();
    return Math.max(0, Math.floor(((run.ended ?? Date.now()) - run.started) / 1000));
  });
  let visibleFiles = $derived.by(() => {
    if (!run || log) return [];
    const active = new Set(run.workers.rows.filter(row => row.status === 'active').map(row => row.task.file));
    const rows: { path: string; done: number; total: number; active: boolean }[] = [];
    for (const path of active) {
      const file = run.files.get(path);
      if (file) rows.push({ path, ...file, active: true });
      if (rows.length >= fileLimit) return rows;
    }
    for (const [path, file] of run.files) {
      if (!active.has(path)) rows.push({ path, ...file, active: false });
      if (rows.length >= fileLimit) break;
    }
    return rows;
  });
</script>

{#snippet pauseDetails()}
  {#if pause && pause.reason !== 'user'}
    <div class="pause">
      <strong>{wb.text[pause.reason]}</strong>
      {#if pause.resume_at_ms}<p>{wb.text.availableAt} · <time datetime={new Date(pause.resume_at_ms).toISOString()}>{wb.date(pause.resume_at_ms)}</time></p>{/if}
      {#if job?.model.startsWith('chatgpt/') && pause.reason === 'quota'}
        <button type="button" class="control mt-2" onclick={() => wb.manageChatGptUsage()}>{wb.text.chatGptManage}</button>
      {/if}
      {#if pause.detail}<details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{pause.detail}</pre></details>{/if}
    </div>
  {/if}
{/snippet}

{#if log}
  {#if wb.run?.log.length}
    <ol class="event-list">
      {#each wb.run.log as { sequence, time, message } (sequence)}
        <li>
          <time class="mono subtle" datetime={new Date(time).toISOString()}>{wb.time(time)}</time>
          <div class="min-w-0">
            <strong>{wb.text[message.event]}</strong>
            {#if message.event === 'progress'}
              <p class="mono subtle">{message.file} · {wb.number(message.done)} / {wb.number(message.total)}</p>
            {:else if message.event === 'plan'}
              <p class="factline">{wb.text.strings} {wb.number(message.total)} · {wb.text.settled} {wb.number(message.settled)}</p>
            {:else if message.event === 'batch_started'}
              <p class="mono subtle">#{message.request_id} · {message.file} · {wb.number(message.entries)}</p>
            {:else if message.event === 'batch_finished'}
              <p class="mono subtle">#{message.request_id}</p>
            {:else if message.event === 'entry_failed'}
              <p class="mono danger-text">{message.key}</p>
              <p class="mono subtle">{message.file}</p>
            {:else if message.event === 'usage'}
              <p class="factline">{wb.text.calls} {wb.number(message.usage.calls)} · {wb.text.apiCost} {wb.job?.api_price_known ? wb.money(message.usage.cost) : '—'}</p>
            {:else if message.event === 'paused' && message.reason !== 'user'}
              <p class="warning-text">{wb.text[message.reason]}</p>
            {/if}
          </div>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="text-xs subtle">{wb.text.noEvents}</p>
  {/if}
{:else if run}
  <div class="stack">
    <section class="summary" aria-label={text.progress}>
      <div class="actions justify-between">
        <h2 class="state" role="status">{run.signal ? wb.text.pausing : run.error ? wb.text.failed : pause ? wb.text.paused : job ? wb.text[wb.jobStatus(job)] : wb.text.starting}</h2>
        {#if job && wb.liveId === job.id && run.ended === null}
          <div class="actions gap-1">
            <button type="button" class="control" disabled={Boolean(run.signal)} onclick={() => wb.signal(wb.jobId, 'pause')}>
              <Pause size={14} strokeWidth={1.5} aria-hidden="true" />{wb.text.pause}
            </button>
            <button type="button" class="icon-control quiet" aria-label={wb.text.cancelJob} title={wb.text.cancelJob} disabled={Boolean(run.signal)}
              onclick={() => wb.open('cancel', job?.id)}>
              <Square size={14} strokeWidth={1.5} aria-hidden="true" />
            </button>
          </div>
        {:else if wb.canResume()}
          <button type="button" class="control" onclick={() => wb.doCommand('resume')}>
            <Play size={13} strokeWidth={1.5} aria-hidden="true" />{wb.text.resume}
          </button>
        {/if}
      </div>
      {#if run.total !== null}
        <div class="figures">
          {#if run.total > 0}<strong class="percentage">{wb.number(Math.floor(100 * run.done / run.total))}<small>%</small></strong>{/if}
          <span class="count"><span>{wb.text.settled}</span> <strong>{wb.number(run.done)}</strong> / {wb.number(run.total)}</span>
        </div>
        {#if run.total > 0}<progress class="run-meter" value={run.done} max={run.total} aria-label={wb.text.progress}></progress>{/if}
      {/if}
      <dl class="metrics">
        {#if elapsed !== null}<div><dt>{wb.text.elapsed}</dt><dd>{Math.floor(elapsed / 60)}:{String(elapsed % 60).padStart(2, '0')}</dd></div>{/if}
        {#if run.ended === null}<div><dt>{wb.text.activeBatches}</dt><dd>{wb.number(run.workers.active)}</dd></div>{/if}
        {#if run.usage}
          <div><dt>{wb.text.calls}</dt><dd>{wb.number(run.usage.calls)}</dd></div>
          <div><dt>{wb.text.tokens}</dt><dd>{wb.number(run.usage.input + run.usage.output)}</dd></div>
          <div><dt>{wb.text.apiCost}</dt><dd>{job?.api_price_known ? wb.money(run.usage.cost) : '—'}</dd></div>
        {/if}
        {#if run.failures}<div><dt>{wb.text.entry_failed}</dt><dd class="danger-text">{wb.number(run.failures)}</dd></div>{/if}
      </dl>
      {@render pauseDetails()}
    </section>
    {#if visibleFiles.length}
      <section class="file-section">
        <h3>{wb.text.fileProgress} <span>{wb.number(run.files.size)}</span></h3>
        <ul>
          {#each visibleFiles as file (file.path)}
            {@const separator = Math.max(file.path.lastIndexOf('/'), file.path.lastIndexOf('\\'))}
            <li class={['file-row', { active: file.active }]}>
              <div><strong title={file.path}>{file.path.slice(separator + 1)}</strong><span class="tabular">{wb.number(file.done)} / {wb.number(file.total)}</span></div>
              {#if separator > 0}<bdi class="mono path">{file.path.slice(0, separator)}</bdi>{/if}
              {#if file.total > 0}<progress class="run-meter" aria-label={file.path} value={file.done} max={file.total}></progress>{/if}
            </li>
          {/each}
        </ul>
        {#if run.files.size > fileLimit}
          <button type="button" class="control quiet mt-2" onclick={() => (fileLimit += 60)}>{wb.text.next} · {wb.number(run.files.size - fileLimit)}</button>
        {/if}
      </section>
    {/if}
  </div>
{:else if wb.job}
  <div class="stack">
    <p class="factline"><strong>{wb.text[wb.jobStatus(wb.job)]}</strong> · <time datetime={new Date(wb.job.updated_ms).toISOString()}>{wb.date(wb.job.updated_ms)}</time></p>
    <p class="mono text-xs subtle">{wb.job.model}</p>
    {#if wb.job.usage.calls}
      <p class="factline">
        <span>{wb.text.calls} <strong>{wb.number(wb.job.usage.calls)}</strong></span>
        <span>{wb.text.tokens} <strong>{wb.number(wb.job.usage.input + wb.job.usage.output)}</strong></span>
        <span>{wb.text.apiCost} <strong>{wb.job.api_price_known ? wb.money(wb.job.usage.cost) : '—'}</strong></span>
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
        <div><dt>{wb.text.sourceLocale} → {wb.text.targetLocale}</dt><dd class="mono">{languagePair(wb.pair)}</dd></div>
      {/if}
      <div><dt>{wb.text.translateModel}</dt><dd class="mono">{wb.settings?.translate_model || wb.text.noModel}</dd></div>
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
  <p class="text-xs subtle">{wb.text.noJob}</p>
{/if}

<style>
  .setup-facts { display: grid; gap: 10px; min-width: 0; }
  .setup-facts dt { color: var(--fg-subtle); font-size: var(--text-2xs); }
  .setup-facts dd { color: var(--fg-2); overflow-wrap: anywhere; }
  .scan-counts { padding-top: 12px; border-top: 1px solid var(--line); }
  .event-list { display: grid; gap: 6px; }
  .event-list li { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px; padding-bottom: 6px; border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .summary { display: grid; gap: 10px; }
  .state { font-weight: 650; color: var(--fg-2); }
  .figures { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 12px; font-variant-numeric: tabular-nums; }
  .percentage { font-size: var(--text-xl); font-weight: 650; line-height: 1.2; }
  .percentage small { font-size: var(--text-sm); }
  .count { display: flex; align-items: baseline; gap: 4px; color: var(--fg-muted); font-size: var(--text-xs); }
  .count strong { color: var(--fg); }
  .metrics { display: grid; grid-template-columns: repeat(auto-fit, minmax(78px, 1fr)); gap: 8px 12px; }
  .metrics dt, .path, .file-section h3 span { color: var(--fg-subtle); font-size: var(--text-2xs); }
  .metrics dd, .file-section h3 span { font-variant-numeric: tabular-nums; }
  .metrics dd { overflow-wrap: anywhere; }
  .pause { padding-inline-start: 8px; border-inline-start: 2px solid var(--warn); color: var(--warn); font-size: var(--text-xs); }
  .file-section { border-top: 1px solid var(--line); padding-top: 12px; }
  .file-section h3 { display: flex; align-items: baseline; gap: 6px; font-weight: 650; }
  .file-row { display: grid; gap: 4px; padding: 10px 0; border-bottom: 1px solid var(--line-soft); font-size: var(--text-xs); }
  .file-row div { display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }
  .file-row strong { min-width: 0; overflow-wrap: anywhere; color: var(--fg-2); }
  .file-row span { flex: none; color: var(--fg-muted); }
  .file-row.active strong::before { content: ''; display: inline-block; width: 6px; height: 6px; margin-inline-end: 6px; border-radius: 50%; background: var(--info); }
  .file-row .run-meter { height: 3px; margin-top: 2px; }
</style>
