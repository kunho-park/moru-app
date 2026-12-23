<script lang="ts">
  import { Cable, Check, ChevronRight, MessageSquare, SlidersHorizontal, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import ClaudeCodeAccount from './ClaudeCodeAccount.svelte';
  import { locales, roles } from './copy';
  import { errorDetail, errorText, type Connections, type Model, type ModelRole, type PresetChoice, type Settings, type SpeechLevel, type TermStyle, type TranslationDefaults } from './ipc';
  import ModelEfforts from './ModelEfforts.svelte';
  import { selectedEfforts, type EffortChoice } from './modelEfforts';
  import Participation from './Participation.svelte';
  import { PlanConnections } from './plans.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { customProvider, isAccount, isLocalModel, modelName, providerName, roleUse } from './providers';
  import { fallbacksFor } from './roleChains';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { settingsCopy } from './settingsCopy';
  import { accountCause } from './signIn.svelte';
  import Stepper from './Stepper.svelte';
  import { autoConcurrency, compactDefault, fixedBudget, isDefaultTuning, limits, translationDefaults, type Tuning } from './translationDefaults';
  import type { WorkbenchState } from './state.svelte';

  let { wb, settings, mode }: { wb: WorkbenchState; settings: Settings; mode: 'models' | 'settings' | 'translation' } = $props();
  // Every role; an empty one uses its default (용어 → 번역, 검수 정리 → 검수, 요약 → 대화).
  const shownRoles: ModelRole[] = ['lead_model', 'translate_model', 'terms_model', 'review_model', 'review_merge_model', 'summarize_model'];
  const builtIns = ['cheap', 'balanced', 'quality', 'local_only'] as const;
  let provider = $state(untrack(() => settings.translate_model.split('/')[0] || 'ollama'));
  let role = $state<ModelRole>('translate_model');
  /** What the picker sets: the role's own model or one of its fallbacks. */
  let slot = $state<'model' | 0 | 1>('model');
  let picking = $state(false);
  let pending = $state(0);
  let connections = $state.raw<Connections | null>(null);
  let presetName = $state('');
  let kept = $state<number | null>(null);
  let compactionDraft = $state('');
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
  const plans = untrack(() => new PlanConnections(wb.client));
  const signInOwner = Symbol();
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
  let roleIds = $derived(shownRoles.flatMap(key => [settings[key], ...chain(key)]));
  // model_facts accepts at most 12 ids.
  const facts = selectedModelFacts(untrack(() => wb.client),
    () => mode === 'models' ? [...new Set([...roleIds, ...settings.approved_chat_models])].slice(0, 12) : []);
  const factFor = (model: string) => isAccount(model) ? plans.find(model) : facts.find(model);
  const lookingUp = (model: string) => isAccount(model) ? plans.loading(model) : facts.loading;
  const named = (model: string) => modelName(model, factFor(model));
  // 자동 is a share of the chat model's window; with none known it never comes.
  let windowUnknown = $derived(!!settings.lead_model && !lookingUp(settings.lead_model) && factFor(settings.lead_model)?.context_tokens == null);
  let effortRows = $derived(selectedEfforts(roleIds, settings.model_efforts, {}, model => factFor(model)?.efforts));
  let numberRows = $derived([['batch_size', copy.batchSize], ['max_batch_chars', copy.batchChars], ['max_refine', copy.repairs]] as const);
  const watchAccounts = () => untrack(() => plans.mount());

  async function save(patch: Partial<Settings>) {
    pending++;
    saved = false;
    problem = null;
    try { await wb.saveSettingsPatch(patch); saved = true; }
    catch (error) { problem = errorText(error); }
    finally { pending--; }
  }

  function chain(key: ModelRole): string[] {
    return settings.fallbacks?.[key] ?? [];
  }

  /** Why the open slot cannot take `model`, as the picker's tag; save checks the same. */
  function refusal(model: Model): string | null {
    if (slot !== 'model') {
      const primary = settings[role];
      if (model.id === primary || chain(role).some((id, at) => id === model.id && at !== slot)) return copy.chosen;
      if (primary && isLocalModel(primary) !== isLocalModel(model.id)) return isLocalModel(primary) ? copy.localOnlyTag : copy.cloudOnlyTag;
    }
    if (role === 'lead_model' && (model.tool_calls === false || (model.context_tokens != null && model.context_tokens < 65_536))) return copy.chatNeeds;
    return null;
  }

  /** Whether a role's model answers now, in the words of its status column. */
  function routeState(model: string, key: ModelRole): string {
    if (!model) return '—';
    const fact = factFor(model);
    if (key === 'lead_model' && (fact?.tool_calls === false || (fact?.context_tokens != null && fact.context_tokens < 65_536))) return copy.chatNeeds;
    if (isAccount(model)) return plans.canAssign(model) ? copy.connected : plans.loading(model) ? '—' : copy.needsLogin;
    if (!connections) return '—';
    const source = model.split('/', 1)[0]!;
    if (isLocalModel(model)) return connections.local.some(([runner]) => runner === source) ? copy.connected : copy.notRunning;
    // The server may need no key, so its address is what makes it usable.
    if (source === customProvider) return settings.custom_server ? copy.connected : copy.needsAddress;
    return connections.keys.includes(source) ? copy.connected : copy.needsKey;
  }

  async function loadConnections() {
    try { connections = await wb.client.call('model_connections', {}); } catch { connections = null; }
  }

  function chooseModel(value: string) {
    if (!plans.canAssign(value)) return;
    void closePicker();
    if (slot === 'model') {
      if (value === settings[role]) return;
      // Fallbacks stay on the model's side: a new local model drops cloud ones and the other way.
      void save({ [role]: value, fallbacks: fallbacksFor(settings.fallbacks, { [role]: value }) });
    } else {
      const next = [...chain(role)];
      next[slot] = value;
      void save({ fallbacks: { ...settings.fallbacks, [role]: [...new Set(next.filter(Boolean))] } });
    }
  }

  function removeFallback(key: ModelRole, index: number) {
    void save({ fallbacks: { ...settings.fallbacks, [key]: chain(key).filter((_, at) => at !== index) } });
  }

  function setCompaction(tokens: number | null) {
    const next = { ...settings.compaction };
    if (tokens === null) delete next.lead_model;
    else next.lead_model = tokens;
    void save({ compaction: next });
  }

  async function command(task: () => Promise<Settings>) {
    pending++;
    saved = false;
    problem = null;
    try { wb.settings = await task(); saved = true; }
    catch (error) { problem = errorText(error); }
    finally { pending--; }
  }

  function applyPreset(preset: PresetChoice) {
    kept = null;
    return command(async () => {
      const result = await wb.client.call('apply_model_preset', { preset, roles: null });
      kept = result.kept.length || null;
      return result.settings;
    });
  }

  function chooseEffort(model: string, value: EffortChoice) {
    const next = { ...settings.model_efforts };
    if (value) next[model] = value;
    else delete next[model];
    void save({ model_efforts: next });
  }

  async function openPicker(next: ModelRole, target: 'model' | 0 | 1 = 'model') {
    role = next;
    slot = target;
    const current = target === 'model' ? settings[next] : chain(next)[target] ?? settings[next];
    provider = (current.includes('/') && current.split('/')[0]) || provider;
    compactionDraft = settings.compaction?.lead_model ? String(settings.compaction.lead_model / 1000) : '';
    picking = true;
    await tick();
    document.getElementById(pickerHeading)?.focus();
  }

  async function usePlan(id: string) {
    // Select synchronously for the account row; keep focus on its cancel action during sign-in.
    provider = id;
    picking = true;
    await tick();
    const plan = plans.of(id);
    if (plan?.account === 'connected' && !plan.action) document.getElementById(pickerHeading)?.focus();
  }

  function codexInstead() {
    plans.chatgpt.cancelLogin(signInOwner);
    void usePlan(plans.codex.provider);
    void plans.codex.login(signInOwner);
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
    <section aria-labelledby={`${id}-roles`} {@attach watchAccounts} {@attach () => { void loadConnections(); }}>
      <div class="section-heading">
        <SlidersHorizontal size={16} strokeWidth={1.5} aria-hidden="true" />
        <h3 id={`${id}-roles`}>{copy.roles}</h3><span class="count">{wb.number(shownRoles.length)}</span>
        {@render status()}
      </div>
      <div class="presets" role="group" aria-label={copy.presets}>
        {#each builtIns as preset (preset)}
          <button class="chip" type="button" disabled={busy} onclick={() => applyPreset({ built_in: preset })}>
            {preset === 'cheap' ? copy.cheap : preset === 'balanced' ? copy.balanced : preset === 'quality' ? copy.quality : copy.localOnly}</button>
        {/each}
        {#each Object.keys(settings.presets ?? {}) as name (name)}
          <span class="saved-preset"><button class="chip" type="button" disabled={busy} onclick={() => applyPreset({ saved: name })}>{name}</button>
            <button class="icon-control quiet" type="button" aria-label={`${copy.deletePreset}: ${name}`} disabled={busy}
              onclick={() => command(() => wb.client.call('delete_model_preset', { name }))}><X size={13} aria-hidden="true" /></button></span>
        {/each}
        <form class="save-preset" onsubmit={(event) => { event.preventDefault(); const name = presetName.trim(); if (name) void command(() => wb.client.call('save_model_preset', { name })).then(() => { presetName = ''; }); }}>
          <input class="field" aria-label={copy.presetName} placeholder={copy.presetName} maxlength="40" bind:value={presetName} disabled={busy} />
          <button class="control quiet" type="submit" disabled={busy || !presetName.trim()}>{copy.savePreset}</button>
        </form>
        {#if kept}<small role="status">{copy.presetKept.replace('{n}', wb.number(kept))}</small>{/if}
      </div>
      <div class={['role-inspector', { picking }]}>
        <table><thead><tr><th>{copy.roles}</th><th>{wb.text.provider}</th><th>{copy.model}</th><th class="numeric">{columns[0]}</th><th class="numeric">{columns[1]}</th><th class="fallbacks">{copy.fallback}</th><th>{copy.status}</th></tr></thead><tbody>
          {#each shownRoles as key (key)}
            {@const value = settings[key]}
            {@const fact = value ? factFor(value) : undefined}
            {@const onDevice = isLocalModel(value)}
            {@const stand = chain(key)}
            <tr class={{ active: picking && role === key }}>
              <th scope="row">{wb.text[roles[key]]}</th>
              <td>{value ? providerName(value) : ''}</td>
              <td><button class="model-trigger" type="button" id={`${id}-${key}`} aria-expanded={picking && role === key}
                disabled={busy} onclick={() => picking && role === key ? closePicker() : openPicker(key)}>
                <span>{value ? named(value) : key === 'terms_model' ? copy.sameAsTranslate : key === 'review_merge_model' ? copy.sameAsReview : key === 'summarize_model' ? copy.sameAsLead : wb.text.noModel}</span><ChevronRight size={14}/></button></td>
              <td class="numeric amount" title={value && fact?.context_tokens == null ? columns[2] : undefined}>{!value ? '' : fact?.context_tokens == null ? '—' : wb.number(fact.context_tokens)}</td>
              <td class="numeric" title={value && !onDevice && (fact?.input_usd_per_m == null || fact.output_usd_per_m == null) ? columns[2] : undefined}>
                {#if value}
                  {#if onDevice}<span class="amount">{usd.format(0)}</span> · {copy.local}
                  {:else if fact?.input_usd_per_m == null || fact.output_usd_per_m == null}—
                  {:else}<span class="amount">{usd.format(fact.input_usd_per_m)}</span> / <span class="amount">{usd.format(fact.output_usd_per_m)}</span>{/if}
                {/if}
              </td>
              <td class="fallbacks" title={stand.join('\n') || undefined}>{stand.length ? stand.map(named).join(' · ') : '—'}</td>
              <td class={['state', { ok: routeState(value, key) === copy.connected }]}>{routeState(value, key)}</td>
            </tr>
          {/each}
        </tbody></table>
        {#if picking}
          <section class="picker" id={`${id}-inspector`} aria-labelledby={pickerHeading}>
            <header>
              <h4 id={pickerHeading} tabindex="-1">{wb.text[roles[role]]} · {slot === 'model' ? copy.model : copy.fallbackSlot.replace('{n}', wb.number(slot + 1))}</h4>
              <button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={closePicker}><X size={15} aria-hidden="true" /></button>
            </header>
            {#if settings[role]}
              <div class="slots" role="group" aria-label={copy.fallback}>
                <button class="chip" type="button" aria-pressed={slot === 'model'} onclick={() => openPicker(role)}>{copy.model}</button>
                {#each chain(role) as fallback, index (fallback)}
                  <span class="saved-preset"><button class="chip" type="button" aria-pressed={slot === index} title={fallback}
                    onclick={() => openPicker(role, index === 0 ? 0 : 1)}>{copy.fallbackSlot.replace('{n}', wb.number(index + 1))} · {named(fallback)}</button>
                    <button class="icon-control quiet" type="button" aria-label={`${copy.removeFallback}: ${named(fallback)}`} disabled={busy}
                      onclick={() => removeFallback(role, index)}><X size={13} aria-hidden="true" /></button></span>
                {/each}
                {#if chain(role).length < 2}
                  <button class="chip" type="button" aria-pressed={slot === chain(role).length}
                    onclick={() => openPicker(role, chain(role).length === 0 ? 0 : 1)}>{copy.addFallback}</button>
                {/if}
              </div>
            {/if}
            {#if role === 'lead_model' && slot === 'model'}
              <div class="general-row compaction">
                <span>{copy.compaction}</span>
                <span class="tuning-controls">
                  <select class="field" value={settings.compaction?.lead_model ? 'tokens' : 'auto'} disabled={busy}
                    onchange={(event) => setCompaction(event.currentTarget.value === 'auto' ? null : 100_000)}>
                    <option value="auto" disabled={windowUnknown}>{copy.compactionAuto}{windowUnknown ? ` · ${copy.windowUnknown}` : ''}</option><option value="tokens">{copy.compactionTokens}</option>
                  </select>
                  {#if settings.compaction?.lead_model}
                    <input class="field tokens" type="number" min="8" max="1000" step="1" aria-label={`${copy.compaction} · ${copy.compactionUnit}`} bind:value={compactionDraft} disabled={busy}
                      onchange={() => { const k = Math.round(Number(compactionDraft)); if (k >= 8 && k <= 1000) setCompaction(k * 1000); }} /><small>{copy.compactionUnit}</small>
                  {/if}
                </span>
              </div>
            {/if}
            <Provider {wb} {plans} bind:provider {columns} disabled={busy} selected={slot === 'model' ? settings[role] : chain(role)[slot]}
              use={slot === 'model' ? roleUse(role) : null} onChoose={chooseModel} unavailable={refusal} />
            {#if slot === 'model' && settings[role]}
              <button class="control quiet" type="button" disabled={busy} onclick={() => chooseModel('')}>{role === 'terms_model' ? copy.sameAsTranslate : role === 'review_merge_model' ? copy.sameAsReview : role === 'summarize_model' ? copy.sameAsLead : wb.text.noModel}</button>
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
        {#each [plans.chatgpt, plans.codex] as plan (plan.provider)}
          <ProviderAccounts {wb} {plan} owner={signInOwner} active={provider.trim() === plan.provider} disabled={busy} onPick={() => usePlan(plan.provider)} onCodex={codexInstead} />
        {/each}
        <ClaudeCodeAccount {wb} claude={plans.claude} owner={signInOwner} active={provider.trim() === plans.claude.provider} disabled={busy} onPick={() => usePlan(plans.claude.provider)} />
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
      <div class="general-row">
        <span>{copy.budget}<small>${wb.number(limits.budget_usd[0])}–${wb.number(limits.budget_usd[1])}</small></span>
        <span class="tuning-controls">
          <label class="check-label"><input type="checkbox" checked={chosen.budget_usd === null}
            onchange={(event) => tune({ budget_usd: event.currentTarget.checked ? null : fixedBudget })} />{copy.estimateBudget}</label>
          {@render stepper('budget_usd', copy.budget, chosen.budget_usd ?? fixedBudget, chosen.budget_usd === null)}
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
      {@render toggle('slow', copy.slow, chosen.slow, () => tune({ slow: !chosen.slow }), copy.slowNote)}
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
    <div role="alert" class="danger-text">{accountCause(wb.text, problem) ?? copy.saveError}
      <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{errorDetail(problem)}</pre></details>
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
  .amount { white-space: nowrap; }
  table th:first-child { width: 16%; }
  table th:nth-child(3) { width: 30%; }
  table th:nth-child(5) { width: max(14ch, 14%); }
  @container (max-width: 720px) { th, td { padding-inline: 6px; } }
  @container (max-width: 720px) { .numeric, .fallbacks { display: none; } table th:first-child { width: 22%; } table th:nth-child(3) { width: 42%; } }
  .presets, .slots { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-bottom: var(--space-2); }
  .saved-preset { display: inline-flex; align-items: center; }
  .chip { min-height: 28px; padding: 2px 10px; color: var(--fg-2); background: var(--surface-2); border-radius: var(--radius-control); font-size: var(--text-xs); }
  .chip[aria-pressed='true'] { color: var(--bg-deep); background: var(--cream); }
  .save-preset { display: inline-flex; gap: 4px; margin-inline-start: auto; }
  .save-preset .field { width: 9rem; min-height: 28px; font-size: var(--text-xs); }
  .fallbacks, .state { color: var(--fg-muted); font-size: var(--text-xs); }
  .state.ok { color: var(--ok); }
  .compaction .tokens { width: 5.5rem; }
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
