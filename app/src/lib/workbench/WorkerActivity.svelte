<script lang="ts">
  import { ArrowDownLeft, ArrowUpRight, ChevronDown, GitFork } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { laneName } from './laneFiles.svelte';
  import { isLocalProvider, modelName } from './providers';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import type { WorkbenchState } from './state.svelte';
  import { termCopy } from './termCopy';
  import { askingLanes } from './termDesk';
  import { workerCopy } from './workerCopy';

  let { wb }: { wb: WorkbenchState } = $props();
  const id = $props.id();
  let text = $derived(workerCopy(wb.locale));
  let workers = $derived(wb.run?.workers);
  let rows = $derived(workers?.rows.toSorted((a, b) =>
    a.finishOrder && b.finishOrder ? b.finishOrder - a.finishOrder
      : a.finishOrder - b.finishOrder || b.started - a.started) ?? []);
  let model = $derived(wb.job?.model ?? '');
  const facts = selectedModelFacts(untrack(() => wb.client), () => model && !isLocalProvider(model.split('/', 1)[0] ?? '') ? [model] : []);
  let termText = $derived(termCopy(wb.locale));
  // A lane asks only while its run translates; a stopped run's questions stay unanswered.
  let asking = $derived(wb.run?.ended === null ? askingLanes(wb.run.terms) : null);
</script>

{#if wb.run && workers}
  <section class="worker-feed" aria-labelledby="{id}-heading">
    <header>
      <GitFork size={16} strokeWidth={1.5} aria-hidden="true" />
      <h2 id="{id}-heading">{text.activity}</h2>
      {#if workers.active}<span class="in-flight">{text.current} {wb.number(workers.active)}</span>{/if}
      {#if model}<span class="model" title={model}>{modelName(model, facts.find(model))}</span>{/if}
    </header>
    {#if rows.length}
      <ol class="requests" aria-label={text.activity}>
        {#each rows as row (row.task.request_id)}
          {@const task = row.task}
          {@const open = workers.selected === task.request_id}
          {@const reply = row.reply}
          {@const itemId = `${id}-request-${task.request_id}`}
          {@const asks = asking?.has(task.request_id) ?? false}
          <li data-state={row.status}>
            <button class="request" data-worker-request={task.request_id} type="button" aria-expanded={open} aria-controls={open ? itemId : undefined}
              aria-label={`${text.request} #${task.request_id} · ${text[task.stage]} · ${laneName(task.file, wb.locale)} · ${text[row.status]}${asks ? ` · ${termText.asking}` : ''}`}
              onclick={() => workers?.select(task.request_id)}>
              <span class="rail" aria-hidden="true"><span></span></span>
              <span class="overview">
                <span class="title">
                  <strong>{text[task.stage]}</strong>
                  <span class="ref mono">#{wb.number(task.request_id)}</span>
                  {#if asks}<span class="asking">{termText.asking}</span>{/if}
                  {#if !open && task.entries > 1}<span class="ref">{wb.text.strings} {wb.number(task.entries)}</span>{/if}
                  <span class="state">{text[row.status]}</span>
                </span>
                <span class="path-tail path mono" title={task.file}><bdi>{task.file}</bdi></span>
                {#if !open && task.samples[0]}
                  <span class="excerpt"><ArrowUpRight size={13} aria-hidden="true" /><span class="sr-only">{wb.text.source}: </span><bdi>{task.samples[0].source}</bdi></span>
                {/if}
                {#if !open && reply}
                  {@const first = reply.samples[0]}
                  {#if first?.translated != null || reply.reason || first}
                    <span class="excerpt answer"><ArrowDownLeft size={13} aria-hidden="true" /><span class="sr-only">{text.replies}: </span><bdi>{first?.translated ?? (reply.reason ? text[reply.reason] : text.noTranslation)}</bdi></span>
                  {/if}
                {/if}
              </span>
              <span class={['chevron', { open }]}><ChevronDown size={15} strokeWidth={1.5} aria-hidden="true" /></span>
            </button>
            {#if open}
              <div class="exchange" id={itemId}>
                <div class="factline">
                  <span>{wb.text.strings} <strong>{wb.number(task.entries)}</strong></span>
                  <time datetime={new Date(row.started).toISOString()}>{wb.time(row.started)}</time>
                  {#if row.ended !== null && row.ended - row.started >= 1000}<span>{wb.text.elapsed} {wb.elapsed(Math.round((row.ended - row.started) / 1000))}</span>{/if}
                </div>
                <section class="turn">
                  <h3><ArrowUpRight size={14} aria-hidden="true" />{text.assignments}<small>{wb.number(task.samples.length)} / {wb.number(task.entries)}</small></h3>
                  {#each task.samples as sample (sample)}
                    <div class="sample"><bdi class="mono key">{sample.key}</bdi><p dir="auto">{sample.source}</p></div>
                  {/each}
                </section>
                {#if reply}
                  <section class="turn response">
                    <h3><ArrowDownLeft size={14} aria-hidden="true" />{text.replies}<small>{wb.number(reply.samples.length)} / {wb.number(task.entries)}</small></h3>
                    {#if reply.reason}<p class="problem">{text[reply.reason]}</p>{/if}
                    {#each reply.samples as sample (sample)}
                      <div class="sample">
                        <bdi class="mono key">{sample.key}</bdi>
                        {#if sample.translated !== null}<p dir="auto">{sample.translated}</p>{:else}<p class="subtle">{text.noTranslation}</p>{/if}
                        {#if sample.errors.length}<details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{sample.errors.join('\n')}</pre></details>{/if}
                      </div>
                    {/each}
                  </section>
                {/if}
              </div>
            {/if}
          </li>
        {/each}
        {#if workers.omitted}<li class="omitted">{text.older} · {wb.number(workers.omitted)}</li>{/if}
      </ol>
    {:else}
      <p class="empty">{wb.run.ended !== null ? text.noRequests : wb.run.preparing ? text[wb.run.preparing.phase] : text.preflight}</p>
    {/if}
  </section>
{/if}

<style>
  .worker-feed { min-width: 0; border-block: 1px solid var(--line); }
  header, .title, .excerpt, h3 { display: flex; align-items: center; gap: 6px; }
  header { gap: 8px; padding: 12px 4px; color: var(--fg-muted); }
  h2, .title strong { color: var(--fg); font-weight: 650; }
  .model, .excerpt bdi { overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .model { min-width: 0; margin-inline-start: auto; font-size: var(--text-2xs); }
  .in-flight { flex: none; color: var(--info); font-size: var(--text-xs); font-variant-numeric: tabular-nums; }
  .requests { max-height: min(48vh, 30rem); overflow: auto; scrollbar-gutter: stable; }
  .requests li { --marker: var(--fg-subtle); }
  li[data-state='active'] { --marker: var(--info); }
  li[data-state='success'] { --marker: var(--ok); }
  li[data-state='partial'], li[data-state='paused'] { --marker: var(--warn); }
  li[data-state='error'] { --marker: var(--danger); }
  .request { width: 100%; min-height: 44px; display: grid; grid-template-columns: 12px minmax(0, 1fr) 16px; gap: 8px; padding: 0 6px; text-align: start; border-radius: var(--radius-control); }
  .request:hover, .request[aria-expanded='true'] { background: var(--surface); }
  .request[aria-expanded='true'] .path { white-space: normal; direction: ltr; }
  .request:focus-visible { outline-offset: -2px; }
  .rail { display: flex; justify-content: center; position: relative; align-self: stretch; }
  .rail::before { content: ''; width: 1px; background: var(--line); }
  .rail span { position: absolute; top: 16px; width: 7px; height: 7px; border: 2px solid var(--marker); border-radius: 50%; background: var(--bg); }
  [data-state='active'] .rail span { background: var(--marker); }
  .overview { min-width: 0; display: grid; gap: 2px; padding: 10px 0; }
  .title { flex-wrap: wrap; }
  .ref, .path, .state, .key, small { font-size: var(--text-2xs); }
  .ref, .path, .key, small, .chevron { color: var(--fg-subtle); }
  .state { color: var(--marker); margin-inline-start: auto; }
  .asking { padding: 0 5px; border-radius: var(--radius-control); color: var(--info); background: var(--info-soft); font-size: var(--text-2xs); }
  .chevron { margin-top: 11px; }
  .chevron.open { transform: rotate(180deg); align-self: start; }
  .excerpt { color: var(--fg-muted); min-width: 0; font-size: var(--text-xs); }
  .excerpt :global(svg) { flex: none; color: var(--fg-subtle); }
  .answer { color: var(--fg); }
  .exchange { margin: 0 4px 8px 12px; padding: 8px 6px 8px 14px; border-inline-start: 1px solid var(--line); display: grid; gap: 10px; }
  h3 { color: var(--fg-2); font-size: var(--text-xs); font-weight: 600; }
  small { margin-inline-start: auto; font-variant-numeric: tabular-nums; }
  .turn { display: grid; gap: 6px; min-width: 0; }
  .sample { border-inline-start: 2px solid var(--line-strong); padding-inline-start: 8px; }
  .response .sample { border-color: var(--marker); }
  .sample p { white-space: pre-wrap; overflow-wrap: anywhere; line-height: var(--leading-body); }
  .problem { font-size: var(--text-xs); color: var(--marker); }
  .omitted, .empty { padding: 8px 4px; font-size: var(--text-xs); color: var(--fg-subtle); }
</style>
