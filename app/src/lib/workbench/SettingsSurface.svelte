<script lang="ts">
  import { ArrowLeft, BookOpen, Cpu, Globe, Keyboard, Languages, Upload, UserRound } from '@lucide/svelte';
  import DiscordAccount from './DiscordAccount.svelte';
  import GlossaryTerms from './GlossaryTerms.svelte';
  import Preferences from './Preferences.svelte';
  import { publicationCopy } from './publication';
  import { settingsCopy } from './settingsCopy';
  import { toolboxCopy } from './toolboxCopy';
  import { jobName, type DialogRequest, type SettingsPage, type WorkbenchState } from './state.svelte';

  let { wb, mode, onclose }: { wb: WorkbenchState; mode: 'models' | 'settings'; onclose: () => void } = $props();
  const pages = [['account', UserRound], ['models', Cpu], ['translation', Languages], ['settings', Globe], ['export', Upload], ['glossary', BookOpen], ['shortcuts', Keyboard]] as const;
  const shortcuts = [['2','review'], ['E','export'], ['U','publish'], ['.','pause'], ['M','models'], [',','settings']] as const;
  // A new request, like the sidebar's 계정, wins over the page picked here.
  let picked = $state.raw<{ request: DialogRequest | null; page: SettingsPage } | null>(null);
  let page: SettingsPage = $derived(picked && picked.request === wb.dialog ? picked.page : wb.dialog?.page ?? mode);
  let copy = $derived(settingsCopy[wb.locale]);
  let artifacts = $derived(publicationCopy(wb.locale));
  let labels = $derived({ account: wb.text.account, models: wb.text.models, translation: copy.translation, settings: copy.general,
    export: wb.text.export, glossary: toolboxCopy(wb.locale).category('glossary'), shortcuts: copy.shortcuts });
</script>

<div class="settings-surface">
  <nav aria-label={wb.text.settings}>
    <h2>{wb.text.settings}</h2>
    {#each pages as [key, Icon] (key)}
      <button type="button" aria-current={page === key ? 'page' : undefined} onclick={() => (picked = { request: wb.dialog, page: key })}><Icon size={16} strokeWidth={1.5} />{labels[key]}</button>
    {/each}
    <button class="back" type="button" onclick={onclose}><ArrowLeft size={16}/>{wb.text.close}</button>
  </nav>
  <main>
    <h1>{labels[page]}</h1>
    {#if page === 'models' || page === 'settings' || page === 'translation'}
      {#if wb.settings}<Preferences {wb} settings={wb.settings} mode={page}/>{/if}
      {#if page === 'settings'}<button class="control setup" type="button" disabled={!!wb.live || wb.attaching || wb.scanning} onclick={() => wb.reopenSetup()}>{wb.text.reopenSetup}</button>{/if}
    {:else if page === 'account'}<DiscordAccount {wb} primary />
    {:else if page === 'export'}
      <dl>
        <div><dt>{artifacts.outputs}</dt><dd>{artifacts.resource} · {artifacts.overrides}</dd></div>
        <div><dt>{artifacts.bilingual}</dt><dd>{copy.off}</dd></div>
        <div><dt>{artifacts.perMod}</dt><dd>{copy.off}</dd></div>
        <div><dt>{wb.text.exportLocation}</dt><dd>{copy.pickOnExport}</dd></div>
      </dl>
      {#if wb.job?.state === 'completed'}
        <div class="job"><strong class="name-original">{jobName(wb.job)}</strong>
          <button class="control" type="button" onclick={() => wb.doCommand('export')}>{wb.text.exportOpen}</button></div>
      {/if}
    {:else if page === 'glossary'}<GlossaryTerms {wb} />
    {:else}
      <dl>{#each shortcuts as [key,label] (key)}<div><dt>{wb.text[label]}</dt><dd><kbd>Ctrl / ⌘ + {key}</kbd></dd></div>{/each}</dl>
    {/if}
  </main>
</div>

<style>
  .settings-surface {grid-column:2 / -1;display:grid;grid-template-columns:148px minmax(0,1fr);min-height:0;min-width:0;height:100%;background:var(--bg)}
  nav {display:flex;flex-direction:column;gap:2px;padding:16px 8px;border-inline-end:1px solid var(--line-soft);overflow:auto}
  h2 {font-size:var(--text-lg);margin:0 10px 10px} nav button {display:flex;align-items:center;gap:10px;text-align:start;min-height:44px;padding:4px 10px;border-radius:var(--radius-control);color:var(--fg-2)}
  nav button:hover,nav button[aria-current] {background:var(--surface);color:var(--fg)} nav button[aria-current] :global(svg) {color:var(--cream)} .back {margin-top:auto}
  nav button { white-space:nowrap; } nav button :global(svg) { flex:none; }
  main {position:relative;min-width:0;overflow:auto;padding:20px} h1 {font-size:var(--text-xl);margin:0 0 16px} .setup {margin-top:16px}
  dl {max-width:600px} dl div {display:flex;align-items:center;justify-content:space-between;gap:16px;border-bottom:1px solid var(--line-soft);padding:10px 0}
  dd {color:var(--fg-2);text-align:end} kbd {font-family:var(--font-mono);color:var(--fg-muted)}
  .job {display:flex;align-items:center;justify-content:space-between;gap:16px;max-width:600px;margin-top:16px}
  .job strong {min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;font-weight:600}
  @media(max-width:900px){.settings-surface{grid-template-columns:132px minmax(0,1fr)}main{padding:14px}nav{padding-inline:4px}}
</style>
