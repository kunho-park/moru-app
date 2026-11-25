<script lang="ts">
  import { ArrowRight, Cable, Check, ChevronRight, SlidersHorizontal, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { ChatGptConnection } from './chatgpt.svelte';
  import { locales, roles } from './copy';
  import { errorDetail, type Locale, type ModelRole, type Settings } from './ipc';
  import Participation from './Participation.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { canAssignModel, chatgptProvider, claudeApiProvider, localProviders, publicProviders } from './providers';
  import { settingsCopy } from './settingsCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb, settings, mode, initialProvider, connection, first = false, done }: {
    wb: WorkbenchState;
    settings: Settings;
    mode: 'models' | 'settings';
    initialProvider?: string;
    connection?: ChatGptConnection;
    first?: boolean;
    done?: () => void;
  } = $props();
  let edits = $state<Partial<Record<ModelRole, string>>>({});
  let provider = $state(untrack(() => initialProvider || settings.translate_model.split('/')[0] || 'ollama'));
  let role = $state<ModelRole>('translate_model');
  let picking = $state(untrack(() => first));
  let busy = $state(false);
  let pendingLocale = $state<Locale | null>(null);
  let saved = $state(false);
  let problem = $state<string | null>(null);
  const id = $props.id();
  const pickerHeading = `${id}-picker`;
  const names = new Map<string, string>([...localProviders, ...publicProviders, [chatgptProvider, 'ChatGPT']]);
  const chatgpt = untrack(() => connection ?? new ChatGptConnection(wb.client));
  function watchAccounts() {
    if (!connection) return untrack(() => chatgpt.mount());
  }
  const allRoles: ModelRole[] = ['lead_model', 'terms_model', 'translate_model', 'review_model', 'review_merge_model', 'summarize_model'];
  let copy = $derived(settingsCopy[wb.locale]);
  let visibleRoles: ModelRole[] = $derived(first ? ['lead_model', 'translate_model'] : allRoles);
  const model = (key: ModelRole) => edits[key] ?? settings[key];
  let dirty = $derived(visibleRoles.some((key) => edits[key] !== undefined && model(key).trim() !== settings[key]));
  let invalid = $derived(visibleRoles.some((key) => model(key).trim() && !/^[^/\s]+\/\S+$/.test(model(key).trim())));
  let blockedModel = $derived(visibleRoles.some((key) => {
    const value = model(key).trim();
    return (first || value !== settings[key]) && !canAssignModel(value, chatgpt.models);
  }));
  let cannotSave = $derived(busy || invalid || blockedModel || (first ? !model('translate_model').trim() : !dirty));

  function editModel(value: string) {
    if (busy) return;
    if (value === settings[role]) delete edits[role];
    else edits[role] = value;
    saved = false;
    problem = null;
  }

  async function openPicker(next: ModelRole, source?: string) {
    role = next;
    provider = source || (model(next).includes('/') && model(next).split('/')[0]) || provider;
    picking = true;
    await tick();
    document.getElementById(pickerHeading)?.focus();
  }

  async function useChatGpt() {
    // Select synchronously for the account row; keep focus on its cancel action during sign-in.
    provider = chatgptProvider;
    picking = true;
    await tick();
    if (chatgpt.account === 'connected' && !chatgpt.action) document.getElementById(pickerHeading)?.focus();
  }

  async function closePicker() {
    picking = false;
    await tick();
    document.getElementById(`${id}-${role}`)?.focus();
  }

  async function save() {
    if (cannotSave) return;
    const patch: Partial<Settings> = {};
    for (const key of visibleRoles) {
      const value = edits[key]?.trim();
      if (value !== undefined && value !== settings[key]) patch[key] = value;
    }
    busy = true;
    problem = null;
    try {
      if (Object.keys(patch).length) await wb.saveSettingsPatch(patch);
      edits = {};
      saved = true;
      done?.();
    } catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }

  async function changeLanguage(locale: Locale) {
    if (busy || locale === settings.ui_locale) return;
    pendingLocale = locale;
    busy = true;
    saved = false;
    problem = null;
    try { await wb.saveSettingsPatch({ ui_locale: locale }); saved = true; }
    catch (error) { problem = errorDetail(error); }
    finally { busy = false; pendingLocale = null; }
  }
</script>

<div class="preferences">
  {#if mode === 'models'}
    <section aria-labelledby={`${id}-roles`} {@attach watchAccounts}>
      <div class="section-heading">
        <SlidersHorizontal size={16} strokeWidth={1.5} aria-hidden="true" />
        <h3 id={`${id}-roles`}>{copy.roles}</h3><span class="count">{wb.number(visibleRoles.length)}</span>
      </div>
      <div class={['role-inspector', { picking }]}>
        <div class="role-list">
          {#each visibleRoles as key (key)}
            {@const value = model(key).trim()}
            {@const split = value.indexOf('/')}
            <button class="role-row" type="button" id={`${id}-${key}`} aria-expanded={picking && role === key}
              aria-controls={picking && role === key ? `${id}-inspector` : undefined}
              disabled={busy} onclick={() => picking && role === key ? closePicker() : openPicker(key)}>
              <span class="role-name"><strong>{wb.text[roles[key]]}</strong>
                {#if key === 'terms_model' || key === 'review_merge_model'}<small>{copy.storedOnly}</small>{/if}
              </span>
              <span class="assignment">
                <span class={{ unset: !value }}>{split < 0 ? value || wb.text.noModel : value.slice(split + 1)}</span>
                {#if split > 0}<small>{names.get(value.slice(0, split)) ?? value.slice(0, split)}</small>{/if}
              </span>
              <ChevronRight size={15} strokeWidth={1.5} aria-hidden="true" />
            </button>
          {/each}
        </div>
        {#if picking}
          <section class="picker" id={`${id}-inspector`} aria-labelledby={pickerHeading}>
            <header>
              <h4 id={pickerHeading} tabindex="-1">{wb.text[roles[role]]} · {copy.model}</h4>
              <button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={closePicker}><X size={15} aria-hidden="true" /></button>
            </header>
            <Provider {wb} {chatgpt} bind:provider connection={!first} disabled={busy} selected={model(role).trim()}
              onChoose={(value) => { if (canAssignModel(value, chatgpt.models)) editModel(value); }} />
            <details class="manual">
              <summary>{copy.manual}</summary>
              <label class="field-label">{wb.text.modelId}
                <input class="field mono" type="text" autocomplete="off" spellcheck="false" value={model(role)}
                  disabled={busy} oninput={(event) => editModel(event.currentTarget.value)} />
              </label>
            </details>
          </section>
        {/if}
      </div>
      {#if invalid}<p role="status" class="danger-text">{wb.text.invalidModel}</p>{/if}
      {#if blockedModel}<p role="status" class="danger-text">{wb.text.chatGptChooseListed}</p>{/if}
      {#if first && !model('translate_model').trim()}<p class="factline">{wb.text.translateModel} · {wb.text.noModel}</p>{/if}
      <div class="save-row">
        <span class="feedback" role="status">
          {#if busy}{wb.text.saving}{:else if dirty}{copy.unsaved}{:else if saved}<Check size={14} aria-hidden="true" />{wb.text.saved}{/if}
        </span>
        <button class="control primary" type="button" onclick={save} disabled={cannotSave}>
          {first ? wb.text.next : wb.text.save}{#if first}<ArrowRight size={15} aria-hidden="true" />{/if}
        </button>
      </div>
      {@render saveProblem()}
    </section>
    {#if !first || provider.trim() === chatgptProvider}
      <section class="accounts" aria-labelledby={`${id}-accounts`}>
        <div class="section-heading"><Cable size={16} strokeWidth={1.5} aria-hidden="true" /><h3 id={`${id}-accounts`}>{copy.accounts}</h3></div>
        <div class="account-rows">
          <ProviderAccounts {wb} {chatgpt} active={provider.trim() === chatgptProvider} disabled={busy}
            onChatGpt={useChatGpt}
            onClaudeApi={first ? undefined : () => openPicker(role, claudeApiProvider)} />
        </div>
      </section>
    {/if}
  {:else}
    <section aria-labelledby={`${id}-general`}>
      <div class="section-heading"><h3 id={`${id}-general`}>{copy.general}</h3>
        <span class="feedback" role="status">{busy ? wb.text.saving : saved ? wb.text.saved : ''}</span>
      </div>
      <label class="general-row"><span>{wb.text.language}</span>
        <select class="field" value={pendingLocale ?? settings.ui_locale} disabled={busy}
          onchange={(event) => changeLanguage(event.currentTarget.value as Locale)}>
          {#each Object.entries(locales) as [code, label] (code)}<option value={code}>{label}</option>{/each}
        </select>
      </label>
      <div class="general-row">
        <span>moru.gg · {wb.text.discord}<small>{wb.account?.name || wb.text.signedOut}</small></span>
        <button class="control quiet" type="button" disabled={busy} onclick={() => wb.open('account')}>{copy.manage}<ChevronRight size={14} aria-hidden="true" /></button>
      </div>
    </section>
    <Participation {wb} />
    {@render saveProblem()}
  {/if}
</div>

{#snippet saveProblem()}
  {#if problem !== null}
    <div role="alert" class="danger-text">{copy.saveError}
      <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{problem}</pre></details>
    </div>
  {/if}
{/snippet}

<style>
  .preferences { display: grid; min-width: 0; gap: var(--space-6); container-type: inline-size; }
  .section-heading, .save-row, .feedback, .picker header { display: flex; align-items: center; gap: var(--space-2); }
  .section-heading { margin-bottom: var(--space-2); color: var(--cream); }
  .section-heading h3 { color: var(--fg); font-weight: 650; font-size: var(--text-base); }
  .section-heading .feedback { margin-inline-start: auto; }
  .count, .feedback, small, .unset { color: var(--fg-muted); font-size: var(--text-xs); }
  .count { font-variant-numeric: tabular-nums; }
  .role-inspector { display: grid; min-width: 0; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--bg); }
  .role-list, .picker { min-width: 0; }
  .role-row { width: 100%; display: grid; grid-template-columns: minmax(68px, .55fr) minmax(0, 1fr) auto; gap: var(--space-2); align-items: center; padding: var(--space-2) var(--space-3); text-align: start; min-height: 40px; }
  .role-row + .role-row { border-top: 1px solid var(--line-soft); }
  .role-row:hover, .role-row[aria-expanded='true'] { background: var(--surface-2); }
  .role-row[aria-expanded='true'] { box-shadow: inset 2px 0 var(--cream); }
  .role-row:focus-visible { outline-offset: -2px; }
  .role-row strong { font-size: var(--text-sm); font-weight: 600; overflow-wrap: anywhere; }
  .role-name, .assignment { display: grid; min-width: 0; overflow-wrap: anywhere; }
  .assignment > span:not(.unset) { font-family: var(--font-mono); font-size: var(--text-xs); color: var(--fg-2); }
  .role-row :global(svg) { color: var(--fg-muted); }
  .picker { padding: var(--space-3); display: grid; align-content: start; gap: var(--space-3); border-top: 1px solid var(--line); }
  .picker header { justify-content: space-between; }
  h4 { font-size: var(--text-sm); font-weight: 650; }
  .manual { border-top: 1px solid var(--line-soft); padding-top: var(--space-2); font-size: var(--text-xs); color: var(--fg-2); }
  .manual summary { cursor: pointer; padding-block: var(--space-1); }
  .manual label { margin-top: var(--space-1); }
  .save-row { justify-content: flex-end; padding-top: var(--space-3); }
  .account-rows { border-block: 1px solid var(--line); }
  .account-rows :global(section.record-card) { padding: var(--space-3) var(--space-1); margin: 0; border: 0; border-radius: 0; background: transparent; }
  .account-rows :global(section + section) { border-top: 1px solid var(--line-soft); }
  .account-rows :global(.factline), .account-rows :global(.control) { font-size: var(--text-xs); }
  .account-rows :global(.provider-path) { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: var(--space-1) var(--space-3); }
  .account-rows :global(.provider-path > .factline) { flex: 1 1 190px; }
  .general-row { display: flex; justify-content: space-between; align-items: center; gap: var(--space-3); padding-block: var(--space-2); border-top: 1px solid var(--line-soft); }
  .general-row > span { min-width: 0; overflow-wrap: anywhere; }
  .general-row select { width: auto; min-width: 110px; }
  .general-row small { display: block; }
  @container (min-width: 560px) {
    .picking { grid-template-columns: minmax(0, .86fr) minmax(0, 1fr); }
    .picker { border-top: none; border-inline-start: 1px solid var(--line); }
  }
</style>
