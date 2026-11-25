<script lang="ts">
  import { ArrowLeft, BookOpen, Cpu, Globe, Keyboard, Upload, UserRound } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import Preferences from './Preferences.svelte';
  import { settingsCopy } from './settingsCopy';
  import { toolboxCopy } from './toolboxCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, mode, onclose }: { wb: WorkbenchState; mode: 'models' | 'settings'; onclose: () => void } = $props();
  type Page = 'models' | 'settings' | 'account' | 'export' | 'glossary' | 'shortcuts';
  let page = $state<Page>(untrack(() => mode));
  const pages = [['account', UserRound], ['models', Cpu], ['settings', Globe], ['export', Upload], ['glossary', BookOpen], ['shortcuts', Keyboard]] as const;
  const shortcuts = [['2','review'], ['E','export'], ['U','publish'], ['.','pause'], ['M','models'], [',','settings']] as const;
  let labels = $derived({ account: wb.text.account, models: wb.text.models, settings: settingsCopy[wb.locale].general,
    export: wb.text.export, glossary: toolboxCopy(wb.locale).category('glossary'), shortcuts: {ko:'단축키',en:'Shortcuts',ja:'ショートカット','zh-CN':'快捷键'}[wb.locale] });
</script>

<div class="settings-surface">
  <nav aria-label={wb.text.settings}>
    <h2>{wb.text.settings}</h2>
    {#each pages as [key, Icon] (key)}
      <button type="button" aria-current={page === key ? 'page' : undefined} onclick={() => page = key}><Icon size={16} strokeWidth={1.5} />{labels[key]}</button>
    {/each}
    <button class="back" type="button" onclick={onclose}><ArrowLeft size={16}/>{wb.text.close}</button>
  </nav>
  <main>
    <h1>{labels[page]}</h1>
    {#if page === 'models' || page === 'settings'}
      {#if wb.settings}<Preferences {wb} settings={wb.settings} mode={page}/>{/if}
      {#if page === 'settings'}<button class="control setup" type="button" disabled={!!wb.live || wb.attaching || wb.scanning} onclick={() => wb.reopenSetup()}>{wb.text.reopenSetup}</button>{/if}
    {:else if page === 'account'}<DiscordAccount {wb}/>
    {:else if page === 'export'}
      {#if wb.job}<p class="factline">{wb.job.modpack}</p><button class="control" type="button" onclick={() => wb.doCommand('export')}>{wb.text.export}</button>{:else}<p class="factline">{wb.text.noJob}</p>{/if}
    {:else if page === 'glossary'}
      <p class="factline">{toolboxCopy(wb.locale).name('glossary list')} · {toolboxCopy(wb.locale).name('glossary import')} · {toolboxCopy(wb.locale).name('glossary export')}</p>
      <button class="control" type="button" onclick={() => wb.open('toolbox')}>{wb.text.toolbox}</button>
    {:else}
      <dl>{#each shortcuts as [key,label] (key)}<div><dt>{wb.text[label]}</dt><dd><kbd>Ctrl / ⌘ + {key}</kbd></dd></div>{/each}</dl>
    {/if}
  </main>
</div>

<style>
  .settings-surface {grid-column:2 / -1;display:grid;grid-template-columns:148px minmax(0,1fr);min-height:0;min-width:0;height:100%;background:var(--bg)}
  nav {display:flex;flex-direction:column;gap:2px;padding:16px 8px;border-inline-end:1px solid var(--line-soft);overflow:auto}
  h2 {font-size:var(--text-lg);margin:0 10px 10px} nav button {display:flex;align-items:center;gap:10px;text-align:start;min-height:34px;padding:4px 10px;border-radius:var(--radius-control);color:var(--fg-2)}
  nav button:hover,nav button[aria-current] {background:var(--surface);color:var(--fg)} nav button[aria-current] :global(svg) {color:var(--cream)} .back {margin-top:auto}
  main {position:relative;min-width:0;overflow:auto;padding:20px} h1 {font-size:var(--text-xl);margin:0 0 16px} .setup {margin-top:16px} .factline {margin-bottom:12px}
  dl {max-width:600px} dl div {display:flex;align-items:center;justify-content:space-between;gap:16px;border-bottom:1px solid var(--line-soft);padding:10px 0} kbd {font-family:var(--font-mono);color:var(--fg-muted)}
  @media(max-width:900px){.settings-surface{grid-template-columns:112px minmax(0,1fr)}main{padding:14px}nav{padding-inline:4px}}
</style>
