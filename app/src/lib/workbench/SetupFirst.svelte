<script lang="ts">
  import example from '../../../resources/tutorial/manifest.json';
  import kube from '../../../resources/tutorial/kubejs/assets/moru/lang/en_us.json';
  import resource from '../../../resources/tutorial/resourcepacks/workbench/assets/moru/lang/en_us.json';
  import LauncherPicker from './LauncherPicker.svelte';
  import { setupCopy } from './setupCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, source = $bindable() }: { wb: WorkbenchState; source: 'example' | 'own' } = $props();
  const group = $props.id();
  const files = [['kubejs/assets/moru/lang/en_us.json', Object.keys(kube).length], ['resourcepacks/workbench/assets/moru/lang/en_us.json', Object.keys(resource).length]] as const;
  let copy = $derived(setupCopy[wb.locale]);
</script>

<div class="choices" role="group" aria-label={copy.selectPack}>
  <section class={{ active: source === 'example' }}>
    <label><input type="radio" name={group} value="example" bind:group={source} /><span><strong>{wb.text.example}</strong><small>{copy.bundled}</small></span></label>
    {#if wb.client.kind === 'native'}
      <div class="files"><p><strong>{example.name}</strong> <span class="mono">v{example.version} · MC {example.minecraft.version}</span></p>
        {#each files as [path,n] (path)}<div><span class="mono">{path}</span><span>{wb.text.strings} {wb.number(n)}</span></div>{/each}
      </div>
      <pre class="sample mono" lang="en">{`${kube['tooltip.moru.repair']}\n${resource['tooltip.moru.iron_chisel']}`}</pre>
    {/if}
    <p class="private">{wb.text.exampleNotPublic}</p>
  </section>
  <section class={{ active: source === 'own' }}>
    <label><input type="radio" name={group} value="own" bind:group={source} /><span><strong>{copy.own}</strong>
      <small>{wb.folder && !wb.example ? wb.folderName : wb.text.noFolder}</small></span></label>
    <div class="launcher"><LauncherPicker {wb} compact onSelect={() => { source = 'own'; }} /></div>
  </section>
</div>

<style>
  .choices { display:grid; grid-template-columns:repeat(2,minmax(0,1fr)); align-items:start; gap:20px; }
  section { min-width:0; padding:16px 20px; border:1px solid var(--line); border-radius:var(--radius-card); background:var(--surface); }
  .active { border-color:var(--cream); } label { display:flex; align-items:flex-start; gap:10px; cursor:pointer; }
  input { width:18px; height:18px; flex:none; margin:2px 0 0; } label strong { font-size:var(--text-md); } small { display:block; margin-top:2px; color:var(--fg-muted); }
  .files, .launcher { border-top:1px solid var(--line-soft); margin-top:16px; padding-top:8px; }
  .files { color:var(--fg-2); font-size:var(--text-sm); } .files p { display:grid; gap:3px; padding-bottom:8px; }
  .files div { display:grid; grid-template-columns:minmax(0,1fr) auto; align-items:center; gap:10px; padding:8px 0; border-top:1px solid var(--line-soft); }
  .mono { font-size:var(--text-xs); overflow-wrap:anywhere; } .sample { white-space:pre-wrap; color:var(--fg-2); background:var(--bg-deep); border-radius:var(--radius-control); border:1px solid var(--line-soft); padding:12px; }
  .private { margin-top:8px; color:var(--fg-muted); font-size:var(--text-xs); }
  @media (max-width:980px) { .choices { grid-template-columns:minmax(0,1fr); } }
</style>
