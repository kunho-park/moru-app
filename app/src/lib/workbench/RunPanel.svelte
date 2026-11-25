<script lang="ts">
  import { Clock3, Pause, Play } from '@lucide/svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, log = false }: { wb: WorkbenchState; log?: boolean } = $props();
  let now = $state(Date.now());
  let fileLimit = $state(60);
  let elapsed = $derived(wb.run ? Math.max(0, Math.floor(((wb.run.ended ?? now) - wb.run.started) / 1000)) : 0);
  let visibleFiles = $derived(wb.run ? Array.from(wb.run.files).slice(0, fileLimit) : []);
  $effect(() => {
    if (!wb.run || wb.run.ended !== null) return;
    now = Date.now();
    const timer = setInterval(() => { now = Date.now(); }, 1000);
    return () => clearInterval(timer);
  });
</script>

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
              <details class="detail-text">
                <summary class="mono danger-text">{message.key}</summary>
                <p class="mono">{message.file}</p>
                <pre class="raw-error mono">{message.errors.join('\n')}</pre>
              </details>
            {:else if message.event === 'usage'}
              <p class="factline">{wb.text.calls} {wb.number(message.usage.calls)} · {wb.text.apiCost} {wb.job?.api_price_known ? wb.money(message.usage.cost) : '—'}</p>
            {:else if message.event === 'paused' && message.pause.detail}
              <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{message.pause.detail}</pre></details>
            {/if}
          </div>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="text-xs subtle">{wb.text.noEvents}</p>
  {/if}
{:else if wb.run}
  {@const run = wb.run}
  <div class="stack">
    <section class="stack">
      <div class="actions justify-between">
        <div class="actions">
          {#if run.total}
            <strong class="text-lg tabular">{wb.number(Math.floor(100 * run.done / run.total))}%</strong>
            <span class="factline">{wb.number(run.done)} / {wb.number(run.total)}</span>
          {:else}
            <strong>{wb.job ? wb.text[wb.jobStatus(wb.job)] : wb.text.starting}</strong>
          {/if}
        </div>
        {#if wb.job && wb.liveId === wb.job.id}
          <button type="button" class="control" disabled={Boolean(run.signal)} onclick={() => wb.signal(wb.jobId, 'pause')}>
            <Pause size={14} strokeWidth={1.5} />{run.signal ? wb.text.pausing : wb.text.pause}
          </button>
        {:else if wb.canResume()}
          <button type="button" class="control primary" onclick={() => wb.open('resume')}>
            <Play size={14} strokeWidth={1.5} />{wb.text.resume}
          </button>
        {/if}
      </div>
      {#if run.total}
        <progress class="run-meter" value={run.done} max={run.total} aria-label={wb.text.progress}></progress>
      {/if}
      <p class="factline">
        <span class="flex items-center gap-1"><Clock3 size={13} strokeWidth={1.5} />{wb.text.elapsed} <strong>{Math.floor(elapsed / 60)}:{String(elapsed % 60).padStart(2, '0')}</strong></span>
        {#if run.usage}
          <span>{wb.text.calls} <strong>{wb.number(run.usage.calls)}</strong></span>
          <span>{wb.text.tokens} <strong>{wb.number(run.usage.input + run.usage.output)}</strong></span>
          <span>{wb.text.apiCost} <strong>{wb.job?.api_price_known ? wb.money(run.usage.cost) : '—'}</strong></span>
        {/if}
        {#if run.failures}<span class="danger-text">{wb.text.entry_failed} {wb.number(run.failures)}</span>{/if}
      </p>
    </section>
    {#if run.batches.size}
      <section class="border-t border-line pt-2">
        <h3 class="factline mb-2">{wb.text.activeBatches} {wb.number(run.batches.size)} <span class="mono ml-auto">{wb.job?.model ?? ''}</span></h3>
        <ul>
          {#each run.batches as [id, batch] (id)}
            <li class="lane-row">
              <p><span class="status-dot" aria-hidden="true"></span><strong>#{id}</strong> <span class="mono">{batch.key}</span></p>
              <p class="flex justify-between gap-2 subtle"><span class="mono">{batch.file}</span><span class="shrink-0 tabular">{wb.number(batch.entries)} · {Math.max(0, Math.floor((now - batch.started) / 1000))}s</span></p>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
    {#if visibleFiles.length}
      <section class="border-t border-line pt-2">
        <h3 class="factline mb-1">{wb.text.fileProgress} {wb.number(run.files.size)}</h3>
        <ul>
          {#each visibleFiles as [path, file] (path)}
            <li class="lane-row">
              <div class="flex justify-between gap-2"><span class="mono">{path}</span><span class="shrink-0 tabular">{wb.number(file.done)} / {wb.number(file.total)}</span></div>
              <progress class="run-meter mt-2" aria-label={path} value={file.done} max={file.total}></progress>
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
    {#if wb.canResume()}
      <div><button type="button" class="control primary" onclick={() => wb.open('resume')}>{wb.text.resume}</button></div>
    {/if}
  </div>
{:else}
  <p class="text-xs subtle">{wb.text.noJob}</p>
{/if}

<style>
  .event-list { display: grid; gap: 6px; }
  .event-list li { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 8px; padding-bottom: 6px; border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .lane-row { display: grid; padding: 8px 0; border-bottom: 1px solid var(--line); font-size: var(--text-xs); }
  .status-dot { display: inline-block; width: 6px; height: 6px; margin-inline-end: 4px; border-radius: 50%; background: var(--tone-2); }
</style>
