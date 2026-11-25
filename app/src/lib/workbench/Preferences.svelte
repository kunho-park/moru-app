<script lang="ts">
  import { ArrowRight, Cable, Check, ChevronRight, SlidersHorizontal, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { ChatGptConnection } from './chatgpt.svelte';
  import { locales, roles } from './copy';
  import { errorDetail, type Locale, type Model, type ModelRole, type Settings } from './ipc';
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
  const headings = {
    ko: ['컨텍스트', '입력 / 출력 · 100만 토큰당', '정보 없음'],
    en: ['Context', 'Input / output · per 1M tokens', 'Unavailable'],
    ja: ['コンテキスト', '入力 / 出力 · 100万トークン当たり', '情報なし'],
    'zh-CN': ['上下文', '输入 / 输出 · 每百万词元', '暂无信息'],
  };
  let columns = $derived(headings[wb.locale]);
  let usd = $derived(new Intl.NumberFormat(wb.locale, { style: 'currency', currency: 'USD', maximumFractionDigits: 6 }));
  let facts = $state.raw<readonly Model[]>([]);
  $effect(() => {
    if (first || mode !== 'models') return;
    const ids = [...new Set(allRoles.map(model).filter(Boolean))];
    let active = true;
    if (ids.length) void wb.client.call('model_facts', { ids }).then(
      (result) => { if (active) facts = result; },
      () => { if (active) facts = []; },
    );
    return () => { active = false; };
  });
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

<svelte:window onkeydown={(event) => {
  if (!first && picking && event.key === 'Escape' && !event.isComposing && !document.querySelector('dialog[open]')) {
    event.preventDefault(); void closePicker();
  }
}} />

<div class="preferences">
  {#if mode === 'models'}
    <section aria-labelledby={`${id}-roles`} {@attach watchAccounts}>
      <div class="section-heading">
        <SlidersHorizontal size={16} strokeWidth={1.5} aria-hidden="true" />
        <h3 id={`${id}-roles`}>{copy.roles}</h3><span class="count">{wb.number(visibleRoles.length)}</span>
      </div>
      <div class={['role-inspector', { picking, desktop: !first }]}>
        {#if !first}
          <table><thead><tr><th>{copy.roles}</th><th>{wb.text.provider}</th><th>{copy.model}</th><th class="numeric">{columns[0]}</th><th class="numeric">{columns[1]}</th></tr></thead><tbody>
            {#each visibleRoles as key (key)}
              {@const value = model(key).trim()}
              {@const split = value.indexOf('/')}
              {@const fact = facts.find((item) => item.id === value)}
              <tr class:active={picking && role === key}>
                <th scope="row">{wb.text[roles[key]]}{#if key === 'terms_model' || key === 'review_merge_model'}<small>{copy.storedOnly}</small>{/if}</th>
                <td>{split > 0 ? names.get(value.slice(0, split)) ?? value.slice(0, split) : '—'}</td>
                <td><button class="model-trigger" type="button" id={`${id}-${key}`} aria-expanded={picking && role === key}
                  disabled={busy} onclick={() => picking && role === key ? closePicker() : openPicker(key)}>
                  <span>{fact?.name || (split < 0 ? value || wb.text.noModel : value.slice(split + 1))}</span><ChevronRight size={14}/></button></td>
                <td class="numeric" title={fact?.context_tokens == null ? columns[2] : undefined}>{fact?.context_tokens == null ? '—' : wb.number(fact.context_tokens)}</td>
                <td class="numeric" title={fact?.input_usd_per_m == null || fact.output_usd_per_m == null ? columns[2] : undefined}>{fact?.input_usd_per_m == null || fact.output_usd_per_m == null ? '—' : `${usd.format(fact.input_usd_per_m)} / ${usd.format(fact.output_usd_per_m)}`}</td>
              </tr>
            {/each}
          </tbody></table>
        {:else}<div class="role-list">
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
        </div>{/if}
        {#if picking}
          <section class="picker" id={`${id}-inspector`} aria-labelledby={pickerHeading}>
            <header>
              <h4 id={pickerHeading} tabindex="-1">{wb.text[roles[role]]} · {copy.model}</h4>
              <button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={closePicker}><X size={15} aria-hidden="true" /></button>
            </header>
            <Provider {wb} {chatgpt} bind:provider connection={!first} columns={first ? undefined : columns} disabled={busy} selected={model(role).trim()}
              onChoose={(value) => { if (canAssignModel(value, chatgpt.models)) { editModel(value); if (!first) void closePicker(); } }} />
            {#if model(role)}
              <button class="control quiet" type="button" disabled={busy} onclick={() => { editModel(''); if (!first) void closePicker(); }}>{wb.text.noModel}</button>
            {/if}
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
  .desktop.role-inspector {display:block}
  table {width:100%;border-collapse:collapse;table-layout:fixed;font-size:var(--text-sm)}
  th, td {text-align:start;padding:8px 12px;border-bottom:1px solid var(--line-soft);overflow-wrap:anywhere}
  thead th {background:var(--surface);font-size:var(--text-xs);font-weight:500;color:var(--fg-muted)}
  .numeric {text-align:end;font-variant-numeric:tabular-nums;color:var(--fg-muted);font-size:var(--text-xs)}
  table th:nth-child(3) {width:30%}
  @container (max-width:565px) {th,td {padding:7px 5px}.numeric {display:none}}
  tbody tr:last-child > * {border-bottom:0} tr.active {background:var(--surface)}
  th small {display:block;font-weight:400} .model-trigger {width:100%;display:flex;align-items:center;justify-content:space-between;gap:4px;min-height:30px;border:1px solid var(--line);border-radius:var(--radius-control);padding:3px 8px;background:var(--bg-deep);text-align:start}
  .model-trigger span {overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.model-trigger :global(svg){flex:none;transform:rotate(90deg)}
  .model-trigger[aria-expanded=true]{outline:2px solid var(--cream)}
  .desktop .picker {position:absolute;inset:0 0 auto auto;min-height:100%;width:min(476px,100%);box-sizing:border-box;padding:16px;background:var(--surface);border-inline-start:1px solid var(--line-strong);box-shadow:var(--shadow-pop);z-index:2}
</style>
