<script lang="ts">
  import { Search } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import type { Model, ModelUse } from './ipc';
  import type { PlanConnections } from './plans.svelte';
  import { isLocalProvider, providerName, recommendedFor } from './providers';
  import type { SetupCatalog } from './setupCatalog.svelte';
  import { setupCopy } from './setupCopy';
  import { signInNotice } from './signIn.svelte';
  import type { WorkbenchState } from './state.svelte';

  type Row = Pick<Model, 'id' | 'name'> & Partial<Omit<Model, 'id' | 'name'>>;
  let { wb, provider, plans, catalog, lead = $bindable(), translation = $bindable(), offered = $bindable(), disabled }: {
    wb: WorkbenchState; provider: string; plans: PlanConnections; catalog: SetupCatalog;
    lead: string; translation: string; disabled: boolean;
    /** The chat model this step filled in, not the person. */
    offered: string;
  } = $props();
  const id = $props.id();
  let copy = $derived(setupCopy[wb.locale]);
  let filter = $state<string>('');
  let query = $state('');
  let toolsOnly = $state(false);
  let limit = $state(75);
  let manual = $state('');
  let manualModels = $state.raw<Row[]>([]);
  const saved = untrack(() => [wb.settings?.lead_model, wb.settings?.translate_model].filter((s): s is string => !!s));
  const local = (model: Row) => isLocalProvider(model.id.split('/', 1)[0]!);
  // Chat runs tools and needs 64K of context; unknown capabilities stay selectable.
  const canChat = (model: Row) => model.tool_calls !== false && (model.context_tokens == null || model.context_tokens >= 65_536);
  let all = $derived.by(() => {
    const rows = new Map<string, Row>();
    for (const model of plans.models) rows.set(model.id, model);
    const sources = [...catalog.states].sort(([a], [b]) => Number(b === provider) - Number(a === provider));
    for (const [, result] of sources) if (result.state === 'ready') for (const model of result.models) rows.set(model.id, model);
    for (const model of manualModels) if (!rows.has(model.id)) rows.set(model.id, model);
    for (const value of [lead, translation, ...saved]) {
      if (value && !rows.has(value) && value.includes('/') && plans.canAssign(value)) rows.set(value, { id: value, name: value.slice(value.indexOf('/') + 1) });
    }
    const remote: Row[] = [], locals: Row[] = [];
    for (const row of rows.values()) (local(row) ? locals : remote).push(row);
    return remote.concat(locals);
  });
  let counts = $derived.by(() => {
    const result = new Map<string, number>();
    for (const model of all) { const source = model.id.split('/', 1)[0]!; result.set(source, (result.get(source) ?? 0) + 1); }
    return result;
  });
  let filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return all.filter(m => (!filter || m.id.startsWith(`${filter}/`)) && (!q || `${m.id} ${m.name}`.toLowerCase().includes(q)) && (!toolsOnly || m.tool_calls === true));
  });
  // A column appears only when some listed model has a value for it.
  let shown = $derived({
    context: filtered.some(m => m.context_tokens != null),
    price: filtered.some(m => local(m) || m.input_usd_per_m != null || m.output_usd_per_m != null),
    tools: filtered.some(m => m.tool_calls != null),
  });
  let width = $derived(4 + Number(shown.context) + Number(shown.price) + Number(shown.tools));
  let manualProvider = $derived(filter || provider);
  let plan = $derived(plans.of(provider));
  let problem = $derived(plan?.problem && signInNotice(wb.text, plan.problem.title, plan.problem));
  let loading = $derived(plan ? plan.catalog.state === 'loading' : catalog.states.get(provider)?.state === 'checking');
  let unknown = $derived(!plan && catalog.states.get(provider)?.state === 'unknown');
  // What the person has not chosen starts from moru's suggestion for the provider they connected, or from the only
  // model there is. Once: a choice taken back stays taken back.
  let preselected = false;
  $effect(() => {
    if (preselected || loading || !all.length) return;
    const own = all.filter(model => model.id.startsWith(`${provider}/`));
    const suggest = (use: ModelUse) => recommendedFor(own, use) ?? (all.length === 1 ? all[0] : undefined);
    const forTranslation = suggest('translate_model'), forChat = suggest('lead_model');
    if (!forTranslation && !forChat) return;
    preselected = true;
    if (!translation && forTranslation) translation = forTranslation.id;
    if (!lead && forChat && canChat(forChat)) lead = offered = forChat.id;
  });
  function addLocal() {
    const name = manual.trim();
    if (!name || /\s/.test(name) || !isLocalProvider(manualProvider) || disabled) return;
    const value = `${manualProvider}/${name}`;
    if (!all.some(m => m.id === value)) manualModels = [...manualModels, { id: value, name }];
    translation = value;
    query = ''; toolsOnly = false; manual = '';
  }
  function price(model: Row) {
    if (local(model)) return wb.money(0);
    const input = model.input_usd_per_m, output = model.output_usd_per_m;
    return input == null && output == null ? '—' : `${input != null ? wb.money(input) : '—'} / ${output != null ? wb.money(output) : '—'}`;
  }
</script>

<div class="model-browser">
  <div class="filters"><button class="chip" type="button" aria-pressed={!filter} onclick={() => { filter = ''; limit = 75; }}>{wb.text.all} <span>{wb.number(all.length)}</span></button>
    {#each counts as [source, n] (source)}<button class="chip" type="button" aria-pressed={filter === source} onclick={() => { filter = source; limit = 75; }}>{providerName(source)} <span>{wb.number(n)}</span></button>{/each}
    <label class="tools"><input type="checkbox" bind:checked={toolsOnly} />{copy.toolsOnly}</label>
  </div>
  {#if all.length > 12 || query}<label class="search"><Search size={14} aria-hidden="true" /><input type="search" placeholder={wb.text.modelSearch} aria-label={wb.text.modelSearch} bind:value={query} /></label>{/if}
  <div class={['table-wrap', { 'long-list': filtered.length > 12 }]}>
    <table aria-label={wb.text.models}>
      <thead><tr><th>{wb.text.models}</th><th>{copy.where}</th>{#if shown.context}<th class="num">{copy.context}</th>{/if}{#if shown.price}<th class="num">{copy.price}</th>{/if}{#if shown.tools}<th>{copy.tools}</th>{/if}<th class="role">{wb.text.chat}</th><th class="role">{wb.text.target}</th></tr></thead>
      <tbody>
        {#each filtered.slice(0,limit) as model, i (model.id)}
          {@const source = model.id.split('/',1)[0]!}
          {#if local(model) && (!i || !local(filtered[i - 1]!))}
            <tr class="divider"><td colspan={width}>{wb.text.local}</td></tr>
          {/if}
          <tr class={{ chosen: lead === model.id || translation === model.id }}>
            <th scope="row"><strong>{model.name}</strong><small>{model.id.slice(source.length + 1)}</small></th>
            <td>{providerName(source)}</td>
            {#if shown.context}<td class="num">{model.context_tokens != null ? wb.number(model.context_tokens) : '—'}</td>{/if}
            {#if shown.price}<td class="num">{price(model)}</td>{/if}
            {#if shown.tools}<td class={{ good: model.tool_calls === true }}>{model.tool_calls == null ? '—' : model.tool_calls ? copy.yes : copy.no}</td>{/if}
            <td class="role"><input type="radio" name={`${id}-lead`} aria-label={`${wb.text.chatModel}: ${model.name}`} checked={lead === model.id} disabled={disabled || !canChat(model)} onchange={() => (lead = model.id)} /></td>
            <td class="role"><input type="radio" name={`${id}-translation`} aria-label={`${wb.text.translateModel}: ${model.name}`} checked={translation === model.id} {disabled} onchange={() => (translation = model.id)} /></td>
          </tr>
        {:else}<tr><td colspan={width} class="empty"><span role="status">{loading ? copy.checking : problem ? problem.cause ?? wb.text[problem.title] : unknown ? copy.unknown : toolsOnly || query.trim() || filter ? wb.text.noMatches : plan && !plan.models ? (plan === plans.claude ? wb.text.claudeChooseListed : wb.text.chatGptChooseListed) : wb.text.noModels}</span></td></tr>{/each}
      </tbody>
    </table>
  </div>
  {#if filtered.length > limit}<button class="control quiet" type="button" onclick={() => (limit += 75)}>{copy.moreModels} · {wb.number(filtered.length - limit)}</button>{/if}
  {#if lead}<button class="control quiet" type="button" {disabled} onclick={() => (lead = '')}>{wb.text.chatModel} · {wb.text.clear}</button>{/if}
  {#if isLocalProvider(manualProvider)}<details class="manual" open={!all.length && !loading}><summary>{wb.text.localName} · {providerName(manualProvider)}</summary>
    <form onsubmit={(e) => { e.preventDefault(); void addLocal(); }}><input type="text" class="field mono" aria-label={wb.text.localName} bind:value={manual} spellcheck="false" autocomplete="off" {disabled} />
      <button class="control" type="submit" disabled={disabled || !manual.trim() || /\s/.test(manual.trim())}>{wb.text.useModel}</button></form></details>{/if}
</div>

<style>
  .model-browser { min-width:0; } .filters { display:flex; flex-wrap:wrap; align-items:center; gap:6px; margin-bottom:12px; }
  .chip { min-height:28px; padding:2px 10px; color:var(--fg-2); background:var(--surface-2); border-radius:var(--radius-control); font-size:var(--text-xs); } .chip span { opacity:.8; }
  .chip[aria-pressed='true'] { color:var(--bg-deep); background:var(--cream); }
  .tools { margin-inline-start:auto; display:flex; align-items:center; gap:8px; min-height:44px; color:var(--fg-muted); font-size:var(--text-xs); cursor:pointer; }
  .tools input { appearance:none; width:28px; height:16px; border-radius:12px; background:var(--surface-2); border:1px solid var(--line); cursor:pointer; }
  .tools input::before { content:''; display:block; width:10px; height:10px; margin:2px; background:var(--fg-muted); border-radius:50%; }
  .tools input:checked { background:var(--sage); } .tools input:checked::before { margin-inline-start:14px; background:var(--on-sage); }
  .search { display:flex; align-items:center; gap:8px; margin:0 0 8px; padding:6px 10px; width:min(100%,360px); background:var(--surface); border:1px solid var(--line); border-radius:var(--radius-control); color:var(--fg-muted); }
  .search input { min-width:0; flex:1; background:transparent; font-size:var(--text-sm); }
  .table-wrap { overflow:auto; border:1px solid var(--line); border-radius:var(--radius-card); }
  .table-wrap.long-list { max-height: min(48vh, 32rem); }
  .long-list thead th { position: sticky; top: 0; z-index: 1; }
  table { width:100%; min-width:520px; border-collapse:collapse; font-size:var(--text-sm); color:var(--fg-2); }
  tbody tr.divider { height:26px; background:var(--bg-deep); color:var(--fg-muted); font-size:var(--text-xs); }
  .divider td { padding-block:4px; }
  th, td { padding:8px 10px; text-align:start; } th:first-child { min-width:140px; } thead th { background:var(--surface); color:var(--fg-muted); font-size:var(--text-xs); font-weight:500; }
  tbody tr { border-top:1px solid var(--line-soft); height:54px; } .chosen { background:var(--surface); }
  tbody th { max-width:230px; overflow-wrap:anywhere; } tbody strong { font-weight:600; color:var(--fg); } small { display:block; color:var(--fg-muted); font:var(--text-xs)/1.45 var(--font-mono); }
  .num { text-align:end; font-variant-numeric:tabular-nums; } .role { text-align:center; } .role input { width:18px; height:18px; margin:0; vertical-align:middle; }
  .good { color:var(--ok); } .empty { color:var(--fg-muted); text-align:center; }
  .manual { font-size:var(--text-xs); color:var(--fg-muted); padding:8px 0; } .manual summary { width:fit-content; min-height:44px; display:flex; align-items:center; cursor:pointer; }
  form { max-width:460px; display:flex; align-items:center; gap:8px; margin:8px 0; } form input { min-width:0; }
  @media (max-width:850px) { table { min-width:440px; } th,td { padding:6px; } th:first-child { min-width:100px; } }
</style>
