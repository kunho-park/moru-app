<script lang="ts">
  import { Check, ChevronDown, ChevronRight, CircleX, Pencil, TriangleAlert } from '@lucide/svelte';
  import { SvelteSet } from 'svelte/reactivity';
  import { rowKey, type Job, type ReviewRow } from './ipc';
  import type { WorkbenchState } from './state.svelte';
  import type { ReviewDesk } from './ReviewDesk.svelte';
  import { placeholderParts, shownText } from './reviewText';
  import ReviewIssues from './ReviewIssues.svelte';
  import { laneName } from './laneFiles.svelte';
  let { wb, d, job, rows }: { wb: WorkbenchState; d: ReviewDesk; job: Job; rows: ReviewRow[] } = $props();
  let closed = new SvelteSet<string>();
  let anchor = $state('');
  // An editor opened from the result list above the table keeps its file group open.
  let editingFile = $derived(d.editing ? d.byKey.get(d.editing)?.id.file : undefined);
  const shut = (file: string) => closed.has(file) && file !== editingFile;
  let groups = $derived.by(() => {
    const m = new Map<string,ReviewRow[]>();
    for (const r of rows) { const g = m.get(r.id.file); if (g) g.push(r); else m.set(r.id.file,[r]); }
    return m;
  });
  let fileStats = $derived.by(() => {
    const counts = new Map<string,{failed:number; warning:number}>();
    for (const r of d.rows) if (r.status === 'failed' || r.status === 'warning') {
      let n = counts.get(r.id.file); if (!n) { n={failed:0,warning:0}; counts.set(r.id.file,n); } n[r.status]++;
    }
    return counts;
  });
  let visible = $derived(rows.filter(r => !shut(r.id.file)));
  let pageSelected = $derived(visible.length > 0 && visible.every(r => d.selection.has(rowKey(r.id))));
  function select(row: ReviewRow, checked: boolean, range: boolean) {
    const key = rowKey(row.id);
    if (range && anchor) {
      const start = d.filtered.findIndex(r => rowKey(r.id) === anchor), end = d.filtered.indexOf(row);
      if (start >= 0 && end >= 0) {
        for (let i = Math.min(start,end); i <= Math.max(start,end); i++) d.select(d.filtered[i]!,checked);
      } else d.select(row,checked);
    } else d.select(row,checked);
    anchor=key; d.clearDraft();
  }
  function reveal(field: HTMLTextAreaElement) {
    field.focus({ preventScroll: true });
    // Scroll the table pane only; scrolling the page would shift the whole window.
    const pane = field.closest<HTMLElement>('.pane-scroll');
    if (!pane) return;
    const box = pane.getBoundingClientRect(), at = field.getBoundingClientRect();
    if (at.top < box.top || at.bottom > box.bottom) pane.scrollTop += at.top - box.top - box.height / 3;
  }
  function prepare(r: ReviewRow) {
    void d.run('preview', async () => {
      d.add(await d.client.call('review_edit', {id: d.id, edits: [{id: r.id, text: d.editText}]}));
      d.editing = null;
    });
  }
</script>
<table>
  <colgroup><col class="cb" /><col class="st" /><col /><col /><col class="act" /></colgroup>
  <thead><tr><th scope="col"><input type="checkbox" aria-label={wb.text.selectShown} checked={pageSelected} indeterminate={!pageSelected && visible.some(r => d.selection.has(rowKey(r.id)))} disabled={!!d.busy || !visible.length} onchange={e => { for (const r of visible) d.select(r,e.currentTarget.checked); d.clearDraft(); }} /></th><th scope="col"><span class="sr-only">{wb.text.review}</span></th><th scope="col">{wb.text.source} · {job.source}</th><th scope="col">{wb.text.target} · {job.target}</th><th scope="col"><span class="sr-only">{wb.text.edit}</span></th></tr></thead>
  {#each groups as [file,items] (file)}
    {@const info = fileStats.get(file)}
    {@const name = laneName(file, wb.locale)}
    <tbody><tr class="file"><th colspan="5" scope="rowgroup"><button aria-expanded={!shut(file)} onclick={() => shut(file) ? closed.delete(file) : closed.add(file)}>
      {#if shut(file)}<ChevronRight size={13} />{:else}<ChevronDown size={13} />{/if}{#if name}<b>{name}</b>{/if}<code title={file}>{file}</code><span class="stats">{#if info?.failed}{wb.text.failed} {wb.number(info.failed)}{/if}{#if info?.warning}{info.failed ? ' · ' : ''}{wb.text.warning} {wb.number(info.warning)}{/if}</span>
    </button></th></tr>
    {#if !shut(file)}{#each items as r (rowKey(r.id))}
      {@const key = rowKey(r.id)}
      <tr class={{ picked: d.selection.has(key) }}>
        <td><input type="checkbox" aria-label={`${wb.text.selected} · ${r.id.key}`} disabled={!!d.busy} checked={d.selection.has(key)} onclick={e => select(r,e.currentTarget.checked,e.shiftKey)} /></td>
        <td class="status" title={wb.text[r.status]}><span class="sr-only">{wb.text[r.status]}</span>{#if r.status === 'failed'}<CircleX size={15} class="danger-text" />{:else if r.status === 'warning'}<TriangleAlert size={15} class="warning-text" />{:else if r.reviewed}<Check size={15} class="ok-text" />{/if}</td>
        <td class="src"><code title={r.id.key}>{r.id.key}</code><p lang={job.source.replaceAll('_','-')}>{#each placeholderParts(r.source_text) as part, i (i)}{#if i % 2}<span class="token">{part}</span>{:else}{part}{/if}{/each}</p></td>
        <td class="target">
          {#if d.editing === key}<textarea class="field" {@attach reveal} aria-label={`${wb.text.edit} · ${r.id.key}`} bind:value={d.editText} disabled={!!d.busy} rows="3" lang={job.target.replaceAll('_','-')}></textarea><div class="acts"><button class="control" disabled={!!d.busy} onclick={() => prepare(r)}>{wb.text.preview}</button><button class="control quiet" disabled={!!d.busy} onclick={() => d.editing = null}>{wb.text.cancel}</button></div>
          {:else}<p lang={job.target.replaceAll('_','-')}>{shownText(r) ?? '—'}</p>{/if}
          {#if r.errors.length}<ReviewIssues {wb} messages={r.errors} source={r.source_text} tone={r.status === 'failed' ? 'bad' : r.status === 'warning' ? 'warn' : null} fallback={wb.text[r.status]} />
          {:else if r.reviewed || r.status !== 'passed'}<small>{r.reviewed ? wb.text.reviewed : wb.text[r.status]}</small>{/if}
        </td>
        <td><button class="edit" aria-label={`${wb.text.edit} · ${r.id.key}`} title={wb.text.edit} disabled={!!d.busy} onclick={() => d.edit(r)}><Pencil size={13} /></button></td>
      </tr>
    {/each}{/if}</tbody>
  {/each}
</table>
<style>
  .token { color:var(--cream); background:var(--surface-3); font:var(--text-xs)/1.3 var(--font-mono); padding:0 2px; border-radius:var(--radius-control); }
  table { width:100%; border-collapse:separate; border-spacing:0; table-layout:fixed; font-size:var(--text-sm); }
  col.cb { width:44px; } col.st { width:36px; } col.act { width:32px; }
  th,td { padding:8px; text-align:start; vertical-align:top; border-bottom:1px solid var(--line-soft); }
  thead th { position:sticky; top:0; z-index:1; padding-block:8px; background:var(--surface); font-size:var(--text-xs); color:var(--fg-muted); font-weight:500; }
  thead th:first-child,td:first-child { padding-inline-start:16px; } input[type='checkbox'] { width:15px; height:15px; vertical-align:middle; accent-color:var(--cream); }
  .file th { padding:0; background:var(--bg-deep); } .file button { display:flex; gap:7px; align-items:center; width:100%; padding:7px 16px; text-align:start; font-size:var(--text-xs); font-weight:450; }
  .file button :global(svg), .file b, .stats { flex:none; } .file b { color:var(--fg); font-size:var(--text-sm); font-weight:600; } .stats { margin-inline-start:auto; color:var(--fg-muted); }
  code { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; font:var(--text-xs)/1.5 var(--font-mono); color:var(--fg-muted); }
  .src { color:var(--fg-2); } p { overflow-wrap:anywhere; white-space:pre-wrap; } .status { padding-block-start:11px; } .picked td { background:var(--cream-soft); }
  small { font-size:var(--text-xs); color:var(--fg-muted); }
  textarea { width:100%; } .edit { min-width:22px; min-height:24px; display:grid; place-items:center; color:var(--fg-muted); } .acts { display:flex; gap:4px; flex-wrap:wrap; margin-top:4px; } .control { font-size:var(--text-xs); }
  @media(max-width:950px) { col.cb { width:29px; } col.st { width:22px; } col.act { width:25px; } th,td { padding:6px 4px; } thead th:first-child,td:first-child { padding-inline-start:8px; } .file button { padding-inline:9px; } }
</style>
