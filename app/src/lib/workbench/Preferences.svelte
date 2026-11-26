<script lang="ts">
  import { Cable, Check, ChevronRight, MessageSquare, SlidersHorizontal, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import { ChatGptConnection } from './chatgpt.svelte';
  import { locales, roles } from './copy';
  import { errorDetail, type ModelRole, type Settings, type SpeechLevel, type TermStyle, type TranslationDefaults } from './ipc';
  import ModelEfforts from './ModelEfforts.svelte';
  import { selectedEfforts, type EffortChoice } from './modelEfforts';
  import Participation from './Participation.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { canAssignModel, chatgptProvider, isLocalProvider, modelName, providerName } from './providers';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { settingsCopy } from './settingsCopy';
  import Stepper from './Stepper.svelte';
  import { autoConcurrency, compactDefault, isDefaultTuning, limits, translationDefaults, type Tuning } from './translationDefaults';
  import type { WorkbenchState } from './state.svelte';

  let { wb, settings, mode }: { wb: WorkbenchState; settings: Settings; mode: 'models' | 'settings' | 'translation' } = $props();
  // 검수 정리 stays hidden until a job uses it; an empty 용어 model uses the translation model.
  const shownRoles: ModelRole[] = ['lead_model', 'translate_model', 'terms_model', 'review_model', 'summarize_model'];
  let provider = $state(untrack(() => settings.translate_model.split('/')[0] || 'ollama'));
  let role = $state<ModelRole>('translate_model');
  let picking = $state(false);
  let pending = $state(0);
  type GeneralPatch = Partial<Pick<Settings, 'ui_locale'>>;
  let pendingGeneral = $state.raw<GeneralPatch | null>(null);
  // Translation settings show a change at once and save in order: the last
  // one wins, and a failed save puts back what is stored.
  let tuningDraft = $state.raw<Tuning | null>(null);
  let tuning: Tuning = $derived(tuningDraft ?? { translation: settings.translation, compact_short_batches: settings.compact_short_batches });
  const speechLevels: SpeechLevel[] = ['auto', 'polite', 'banmal', 'hage'];
  const termStyles: TermStyle[] = ['auto', 'translate', 'transliterate'];
  let saved = $state(false);
  let problem = $state<string | null>(null);
  const id = $props.id();
  const pickerHeading = `${id}-picker`;
  const chatgpt = untrack(() => new ChatGptConnection(wb.client));
  let copy = $derived(settingsCopy[wb.locale]);
  const headings = {
    ko: ['컨텍스트', '입력 / 출력 · 100만 토큰당', '정보 없음'],
    en: ['Context', 'Input / output · per 1M tokens', 'Unavailable'],
    ja: ['コンテキスト', '入力 / 出力 · 100万トークン当たり', '情報なし'],
    'zh-CN': ['上下文', '输入 / 输出 · 每百万词元', '暂无信息'],
  };
  let columns = $derived(headings[wb.locale]);
  let usd = $derived(new Intl.NumberFormat(wb.locale, { style: 'currency', currency: 'USD', maximumFractionDigits: 6 }));
  let busy = $derived(pending > 0);
  let roleIds = $derived(shownRoles.map(key => settings[key]));
  // model_facts accepts at most 12 ids.
  const facts = selectedModelFacts(untrack(() => wb.client),
    () => mode === 'models' ? [...new Set([...roleIds, ...settings.approved_chat_models])].slice(0, 12) : []);
  const managed = (model: string) => model.startsWith(`${chatgptProvider}/`);
  const factFor = (model: string) => managed(model) ? chatgpt.models?.find(item => item.id === model) : facts.find(model);
  const lookingUp = (model: string) => managed(model) ? chatgpt.catalog.state === 'loading' : facts.loading;
  const named = (model: string) => modelName(model, factFor(model));
  let effortRows = $derived(selectedEfforts(roleIds, settings.model_efforts, {}, model => factFor(model)?.efforts));
  let numberRows = $derived([['batch_size', copy.batchSize], ['max_batch_chars', copy.batchChars], ['max_refine', copy.repairs]] as const);
  const watchAccounts = () => untrack(() => chatgpt.mount());

  async function save(patch: Partial<Settings>) {
    pending++;
    saved = false;
    problem = null;
    try { await wb.saveSettingsPatch(patch); saved = true; }
    catch (error) { problem = errorDetail(error); }
    finally { pending--; }
  }

  function chooseModel(value: string) {
    if (!canAssignModel(value, chatgpt.models)) return;
    void closePicker();
    if (value !== settings[role]) void save({ [role]: value });
  }

  function chooseEffort(model: string, value: EffortChoice) {
    const next = { ...settings.model_efforts };
    if (value) next[model] = value;
    else delete next[model];
    void save({ model_efforts: next });
  }

  async function openPicker(next: ModelRole, source?: string) {
    role = next;
    provider = source || (settings[next].includes('/') && settings[next].split('/')[0]) || provider;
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

  async function changeGeneral(patch: GeneralPatch) {
    if (busy) return;
    pendingGeneral = patch;
    await save(patch);
    pendingGeneral = null;
  }

  async function tune(change: Partial<TranslationDefaults>, compact = tuning.compact_short_batches) {
    const next = { translation: { ...tuning.translation, ...change }, compact_short_batches: compact };
    tuningDraft = next;
    await save(next);
    if (tuningDraft === next) tuningDraft = null;
  }

  // Like the job defaults, the switch shows its new position while it saves.
  let existingDraft = $state<boolean | null>(null);
  async function flipExisting() {
    const next = !(existingDraft ?? settings.check_existing);
    existingDraft = next;
    await save({ check_existing: next });
    if (existingDraft === next) existingDraft = null;
  }
</script>

<svelte:window onkeydown={(event) => {
  if (picking && event.key === 'Escape' && !event.isComposing && !document.querySelector('dialog[open]')) {
    event.preventDefault(); void closePicker();
  }
}} />

<div class="preferences">
  {#if mode === 'models'}
    <section aria-labelledby={`${id}-roles`} {@attach watchAccounts}>
      <div class="section-heading">
        <SlidersHorizontal size={16} strokeWidth={1.5} aria-hidden="true" />
        <h3 id={`${id}-roles`}>{copy.roles}</h3><span class="count">{wb.number(shownRoles.length)}</span>
        {@render status()}
      </div>
      <div class={['role-inspector', { picking }]}>
        <table><thead><tr><th>{copy.roles}</th><th>{wb.text.provider}</th><th>{copy.model}</th><th class="numeric">{columns[0]}</th><th class="numeric">{columns[1]}</th></tr></thead><tbody>
          {#each shownRoles as key (key)}
            {@const value = settings[key]}
            {@const fact = value ? factFor(value) : undefined}
            {@const local = isLocalProvider(value.split('/', 1)[0]!)}
            <tr class={{ active: picking && role === key }}>
              <th scope="row">{wb.text[roles[key]]}</th>
              <td>{value ? providerName(value) : ''}</td>
              <td><button class="model-trigger" type="button" id={`${id}-${key}`} aria-expanded={picking && role === key}
                disabled={busy} onclick={() => picking && role === key ? closePicker() : openPicker(key)}>
                <span>{value ? named(value) : key === 'terms_model' ? copy.sameAsTranslate : wb.text.noModel}</span><ChevronRight size={14}/></button></td>
              <td class="numeric" title={value && fact?.context_tokens == null ? columns[2] : undefined}>{!value ? '' : fact?.context_tokens == null ? '—' : wb.number(fact.context_tokens)}</td>
              <td class="numeric" title={value && !local && (fact?.input_usd_per_m == null || fact.output_usd_per_m == null) ? columns[2] : undefined}>
                {#if !value}{:else if local}{usd.format(0)} · {copy.local}{:else if fact?.input_usd_per_m == null || fact.output_usd_per_m == null}—{:else}{usd.format(fact.input_usd_per_m)} / {usd.format(fact.output_usd_per_m)}{/if}
              </td>
            </tr>
          {/each}
        </tbody></table>
        {#if picking}
          <section class="picker" id={`${id}-inspector`} aria-labelledby={pickerHeading}>
            <header>
              <h4 id={pickerHeading} tabindex="-1">{wb.text[roles[role]]} · {copy.model}</h4>
              <button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={closePicker}><X size={15} aria-hidden="true" /></button>
            </header>
            <Provider {wb} {chatgpt} bind:provider {columns} disabled={busy} selected={settings[role]} onChoose={chooseModel} />
            {#if settings[role]}
              <button class="control quiet" type="button" disabled={busy} onclick={() => chooseModel('')}>{role === 'terms_model' ? copy.sameAsTranslate : wb.text.noModel}</button>
            {/if}
          </section>
        {/if}
      </div>
      <ModelEfforts {wb} rows={effortRows} loading={lookingUp} name={named} disabled={busy} choose={chooseEffort} />
      {@render saveProblem()}
    </section>
    {#if settings.approved_chat_models.length}
      <section aria-labelledby={`${id}-approvals`}>
        <div class="section-heading">
          <MessageSquare size={16} strokeWidth={1.5} aria-hidden="true" />
          <h3 id={`${id}-approvals`}>{copy.approvals}</h3><span class="count">{wb.number(settings.approved_chat_models.length)}</span>
        </div>
        <ul class="approvals">
          {#each settings.approved_chat_models as model (model)}
            <li><span class="approved"><strong>{named(model)}</strong><small>{providerName(model)}</small></span>
              <button class="control quiet" type="button" disabled={busy}
                onclick={() => save({ approved_chat_models: settings.approved_chat_models.filter(item => item !== model) })}>{copy.revoke}</button></li>
          {/each}
        </ul>
      </section>
    {/if}
    <section class="accounts" aria-labelledby={`${id}-accounts`}>
      <div class="section-heading"><Cable size={16} strokeWidth={1.5} aria-hidden="true" /><h3 id={`${id}-accounts`}>{copy.accounts}</h3></div>
      <div class="account-rows">
        <ProviderAccounts {wb} {chatgpt} active={provider.trim() === chatgptProvider} disabled={busy} onChatGpt={useChatGpt} />
      </div>
    </section>
  {:else if mode === 'translation'}
    {@const chosen = tuning.translation}
    <section aria-labelledby={`${id}-tuning`}>
      <div class="section-heading">
        <h3 id={`${id}-tuning`}>{copy.newJobs}</h3>{@render status()}
        <button class="control quiet" type="button" disabled={isDefaultTuning(tuning)} onclick={() => tune(translationDefaults, compactDefault)}>{copy.reset}</button>
      </div>
      <div class="general-row">
        <span>{copy.concurrency}{@render range('max_concurrent')}</span>
        <span class="tuning-controls">
          <label class="check-label"><input type="checkbox" checked={chosen.max_concurrent === null}
            onchange={(event) => tune({ max_concurrent: event.currentTarget.checked ? null : autoConcurrency })} />{copy.auto}</label>
          {@render stepper('max_concurrent', copy.concurrency, chosen.max_concurrent ?? autoConcurrency, chosen.max_concurrent === null)}
        </span>
      </div>
      {#each numberRows as [key, label] (key)}
        <div class="general-row"><span>{label}{@render range(key)}</span>{@render stepper(key, label, chosen[key], false)}</div>
      {/each}
      <label class="general-row"><span>{copy.speech}</span>
        <select class="field" value={chosen.speech_level} onchange={(event) => tune({ speech_level: event.currentTarget.value as SpeechLevel })}>
          {#each speechLevels as level (level)}<option value={level}>{copy[level]}</option>{/each}
        </select>
      </label>
      <label class="general-row"><span>{copy.termStyle}</span>
        <select class="field" value={chosen.term_style} onchange={(event) => tune({ term_style: event.currentTarget.value as TermStyle })}>
          {#each termStyles as style (style)}<option value={style}>{copy[style]}</option>{/each}
        </select>
      </label>
      {@render toggle('names', copy.namesFirst, chosen.use_graph, () => tune({ use_graph: !chosen.use_graph }), null)}
      {@render toggle('memory', copy.memory, !chosen.no_tm, () => tune({ no_tm: !chosen.no_tm }), null)}
      {@render toggle('curate', copy.curateTerms, chosen.curate_terms, () => tune({ curate_terms: !chosen.curate_terms }), null)}
      {@render toggle('questions', copy.termQuestions, chosen.term_questions, () => tune({ term_questions: !chosen.term_questions }), null)}
      {@render toggle('previous', copy.reusePrevious, chosen.reuse_previous, () => tune({ reuse_previous: !chosen.reuse_previous }), null)}
      {@render toggle('compact', copy.compact, tuning.compact_short_batches, () => tune({}, !tuning.compact_short_batches),
        copy.compactFact.replace('{n}', wb.number(2 * chosen.batch_size)))}
    </section>
    <section aria-labelledby={`${id}-before`}>
      <div class="section-heading"><h3 id={`${id}-before`}>{copy.beforeTranslating}</h3></div>
      {@render toggle('existing', copy.findExisting, existingDraft ?? settings.check_existing, flipExisting, null)}
    </section>
    {@render saveProblem()}
  {:else}
    <section aria-labelledby={`${id}-general`}>
      <div class="section-heading"><h3 id={`${id}-general`}>{copy.general}</h3>{@render status()}</div>
      <label class="general-row"><span>{wb.text.language}</span>
        <select class="field" value={pendingGeneral?.ui_locale ?? settings.ui_locale} disabled={busy}
          onchange={(event) => changeGeneral({ ui_locale: event.currentTarget.value as Settings['ui_locale'] })}>
          {#each Object.entries(locales) as [code, label] (code)}<option value={code}>{label}</option>{/each}
        </select>
      </label>
      <div class="general-row">
        <span>moru.gg · {wb.text.discord}<small>{wb.account?.name || wb.text.signedOut}</small></span>
        <button class="control quiet" type="button" onclick={() => wb.openSettings('account')}>{copy.manage}<ChevronRight size={14} aria-hidden="true" /></button>
      </div>
    </section>
    <Participation {wb} />
    {@render saveProblem()}
  {/if}
</div>

{#snippet status()}
  <span class="feedback" role="status">{#if busy}{wb.text.saving}{:else if saved}<Check size={14} aria-hidden="true" />{wb.text.saved}{/if}</span>
{/snippet}

{#snippet range(key: keyof typeof limits)}
  <small>{wb.number(limits[key][0])}–{wb.number(limits[key][1])}</small>
{/snippet}

{#snippet stepper(key: keyof typeof limits, label: string, value: number, disabled: boolean)}
  <Stepper {value} {label} {disabled} min={limits[key][0]} max={limits[key][1]} step={limits[key][2]}
    less={copy.decrease} more={copy.increase} onchange={(next) => tune({ [key]: next })} />
{/snippet}

{#snippet toggle(name: string, label: string, on: boolean, flip: () => void, detail: string | null)}
  <div class="general-row">
    <label for={`${id}-${name}`}>{label}{#if detail}<small id={`${id}-${name}-detail`}>{detail}</small>{/if}</label>
    <button id={`${id}-${name}`} type="button" class="batch-switch" role="switch" aria-label={label}
      aria-describedby={detail ? `${id}-${name}-detail` : undefined} aria-checked={on} onclick={flip}></button>
  </div>
{/snippet}

{#snippet saveProblem()}
  {#if problem !== null}
    <div role="alert" class="danger-text">{copy.saveError}
      <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{problem}</pre></details>
    </div>
  {/if}
{/snippet}

<style>
  .preferences { display: grid; min-width: 0; gap: var(--space-6); container-type: inline-size; }
  .section-heading, .feedback, .picker header { display: flex; align-items: center; gap: var(--space-2); }
  .section-heading { margin-bottom: var(--space-2); color: var(--cream); }
  .section-heading h3 { color: var(--fg); font-weight: 650; font-size: var(--text-base); }
  .section-heading .feedback { margin-inline-start: auto; }
  .section-heading .control { min-height: 28px; padding-block: 2px; font-size: var(--text-xs); }
  .tuning-controls { display: flex; flex: none; align-items: center; gap: var(--space-3); }
  .tuning-controls .check-label { align-items: center; min-height: 32px; color: var(--fg-2); cursor: pointer; }
  .tuning-controls .check-label input { margin-top: 0; }
  .count, .feedback, small { color: var(--fg-muted); font-size: var(--text-xs); }
  .count { font-variant-numeric: tabular-nums; }
  .role-inspector { position: relative; min-width: 0; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--bg); }
  .picker { position: absolute; inset: 0 0 auto auto; z-index: 2; min-width: 0; min-height: 100%; width: min(476px, 100%); box-sizing: border-box; padding: 16px; display: grid; align-content: start; gap: var(--space-3); background: var(--surface); border-inline-start: 1px solid var(--line-strong); box-shadow: var(--shadow-pop); }
  .picker header { justify-content: space-between; }
  h4 { font-size: var(--text-sm); font-weight: 650; }
  table { width: 100%; border-collapse: collapse; table-layout: fixed; font-size: var(--text-sm); }
  th, td { text-align: start; padding: 8px 12px; border-bottom: 1px solid var(--line-soft); overflow-wrap: anywhere; }
  tbody tr { height: 52px; }
  thead th { background: var(--surface); font-size: var(--text-xs); font-weight: 500; color: var(--fg-muted); }
  .numeric { text-align: end; font-variant-numeric: tabular-nums; color: var(--fg-muted); font-size: var(--text-xs); }
  table th:nth-child(3) { width: 30%; }
  @container (max-width: 565px) { th, td { padding: 7px 5px; } .numeric { display: none; } }
  tbody tr:last-child > * { border-bottom: 0; }
  tr.active { background: var(--surface); }
  .model-trigger { width: 100%; display: flex; align-items: center; justify-content: space-between; gap: 4px; min-height: 36px; border: 1px solid var(--line); border-radius: var(--radius-control); padding: 3px 8px; background: var(--bg-deep); text-align: start; }
  .model-trigger span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .model-trigger :global(svg) { flex: none; transform: rotate(90deg); }
  .model-trigger[aria-expanded='true'] { outline: 2px solid var(--cream); }
  .approvals { border-block: 1px solid var(--line); }
  .approvals li { display: flex; align-items: center; justify-content: space-between; gap: var(--space-3); min-height: 44px; padding: var(--space-1); }
  .approvals li + li { border-top: 1px solid var(--line-soft); }
  .approved { display: grid; min-width: 0; overflow-wrap: anywhere; }
  .approved strong { font-size: var(--text-sm); font-weight: 600; }
  .account-rows { border-block: 1px solid var(--line); }
  .account-rows :global(section.record-card) { padding: var(--space-3) var(--space-1); margin: 0; border: 0; border-radius: 0; background: transparent; }
  .account-rows :global(.factline), .account-rows :global(.control) { font-size: var(--text-xs); }
  .general-row { display: flex; justify-content: space-between; align-items: center; gap: var(--space-3); min-height: 44px; padding-block: var(--space-2); border-top: 1px solid var(--line-soft); }
  .general-row > span { min-width: 0; overflow-wrap: anywhere; }
  .general-row select { width: auto; min-width: 110px; }
  .general-row small { display: block; }
  .batch-switch { width: 44px; height: 44px; flex: none; display: grid; align-items: center; justify-items: start; }
  .batch-switch::after { content: ''; width: 29px; height: 17px; border-radius: 99px; background: var(--bg-deep); border: 1px solid var(--line-strong); grid-area: 1/1; }
  .batch-switch::before { content: ''; width: 11px; height: 11px; border-radius: 50%; background: var(--fg-muted); grid-area: 1/1; z-index: 1; margin-inline-start: 3px; }
  .batch-switch[aria-checked='true']::after { background: var(--sage); border-color: var(--sage); }
  .batch-switch[aria-checked='true']::before { background: var(--on-sage); margin-inline-start: 15px; }
  @media (forced-colors: active) { .batch-switch::before { background: ButtonText; forced-color-adjust: none; } }
</style>
