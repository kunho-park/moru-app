<script lang="ts">
  import { Cable, Check, ChevronRight, MessageSquare, Plus, SlidersHorizontal, X } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import ClaudeCodeAccount from './ClaudeCodeAccount.svelte';
  import { locales, roles } from './copy';
  import { flowCopy, fmt } from './flowCopy';
  import { errorDetail, errorText, type AiConnection, type Connections, type Model, type ModelRole, type PresetChoice, type Settings, type SettingsPatch, type SpeechLevel, type TermStyle, type TranslationDefaults } from './ipc';
  import ModelEfforts from './ModelEfforts.svelte';
  import { selectedEfforts, type EffortChoice } from './modelEfforts';
  import { PlanConnections } from './plans.svelte';
  import Provider from './Provider.svelte';
  import ProviderAccounts from './ProviderAccounts.svelte';
  import { customProvider, isAccount, isLocalModel, modelName, pictureReaderFor, providerName, roleUse } from './providers';
  import { fallbacksFor } from './roleChains';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { settingsCopy } from './settingsCopy';
  import { accountCause } from './signIn.svelte';
  import Stepper from './Stepper.svelte';
  import type { WorkbenchState } from './state.svelte';
  import type { ThemeMode, ThemePreference } from './theme.svelte';
  import { autoConcurrency, compactDefault, fixedBudget, isDefaultTuning, limits, translationDefaults, type Tuning } from './translationDefaults';

  let { wb, settings, theme, mode }: {
    wb: WorkbenchState;
    settings: Settings;
    theme: ThemePreference;
    mode: 'models' | 'ai' | 'settings' | 'translation';
  } = $props();

  type RoleRowKey = ModelRole | 'pictures_model';
  const shownRoles: RoleRowKey[] = ['lead_model', 'translate_model', 'terms_model', 'pictures_model', 'review_model', 'review_merge_model', 'summarize_model'];
  const builtIns = ['cheap', 'balanced', 'quality', 'local_only'] as const;
  const themeChoices: ThemeMode[] = ['dark', 'light', 'system'];
  const speechLevels: SpeechLevel[] = ['auto', 'polite', 'banmal', 'hage'];
  const termStyles: TermStyle[] = ['auto', 'translate', 'transliterate'];

  let provider = $state(untrack(() => settings.translate_model.split('/')[0] || 'ollama'));
  let role = $state<RoleRowKey>('translate_model');
  let slot = $state<'model' | 0 | 1>('model');
  let picking = $state(false);
  let pending = $state(0);
  let connections = $state.raw<Connections | null>(null);
  let aiConnections = $state.raw<AiConnection[]>([]);
  let presetName = $state('');
  let kept = $state<number | null>(null);
  let compactionDraft = $state('');
  let newSkipMod = $state('');

  type GeneralPatch = Partial<Pick<Settings, 'ui_locale' | 'auto_apply' | 'notify'>>;
  let pendingGeneral = $state.raw<GeneralPatch | null>(null);
  let tuningDraft = $state.raw<Tuning | null>(null);
  let tuning: Tuning = $derived(tuningDraft ?? { translation: settings.translation, compact_short_batches: settings.compact_short_batches });
  let saved = $state(false);
  let problem = $state<string | null>(null);

  const id = $props.id();
  const pickerHeading = `${id}-picker`;
  const plans = untrack(() => new PlanConnections(wb.client));
  const signInOwner = Symbol();

  let copy = $derived(settingsCopy[wb.locale]);
  let f = $derived(flowCopy(wb.locale));
  const headings = {
    ko: ['컨텍스트', '입력 / 출력 · 100만 토큰당', '정보 없음'],
    en: ['Context', 'Input / output · per 1M tokens', 'Unavailable'],
    ja: ['コンテキスト', '入力 / 出力 · 100万トークン当たり', '情報なし'],
    'zh-CN': ['上下文', '输入 / 输出 · 每百万词元', '暂无信息'],
  };
  let columns = $derived(headings[wb.locale]);
  let usd = $derived(new Intl.NumberFormat(wb.locale, { style: 'currency', currency: 'USD', maximumFractionDigits: 6 }));
  let busy = $derived(pending > 0);
  let roleIds = $derived(shownRoles.flatMap((key) => [roleValue(key), ...chain(key)]));
  const facts = selectedModelFacts(untrack(() => wb.client),
    () => (mode === 'models' || mode === 'ai') ? [...new Set([...roleIds, ...settings.approved_chat_models])].slice(0, 12) : []);
  const factFor = (model: string) => isAccount(model) ? plans.find(model) : facts.find(model);
  const lookingUp = (model: string) => isAccount(model) ? plans.loading(model) : facts.loading;
  const named = (model: string) => modelName(model, factFor(model));
  let windowUnknown = $derived(!!settings.lead_model && !lookingUp(settings.lead_model) && factFor(settings.lead_model)?.context_tokens == null);
  let effortRows = $derived(selectedEfforts(roleIds, settings.model_efforts, {}, (model) => factFor(model)?.efforts));
  let numberRows = $derived([['batch_size', copy.batchSize], ['max_batch_chars', copy.batchChars], ['max_refine', copy.repairs]] as const);
  const watchAccounts = () => untrack(() => plans.mount());

  async function save(patch: SettingsPatch) {
    pending++;
    saved = false;
    problem = null;
    try { await wb.saveSettingsPatch(patch); saved = true; }
    catch (error) { problem = errorText(error); }
    finally { pending--; }
  }

  function roleValue(key: RoleRowKey): string {
    return key === 'pictures_model' ? (settings.pictures_model ?? '') : settings[key];
  }

  function roleTitle(key: RoleRowKey): string {
    return key === 'pictures_model' ? wb.text.pictures_model : wb.text[roles[key]];
  }

  function emptyRoleLabel(key: RoleRowKey): string {
    if (key === 'pictures_model') return copy.followPreset;
    if (key === 'terms_model') return copy.sameAsTranslate;
    if (key === 'review_merge_model') return copy.sameAsReview;
    if (key === 'summarize_model') return copy.sameAsLead;
    return wb.text.noModel;
  }

  function chain(key: RoleRowKey): string[] {
    return key === 'pictures_model' ? [] : (settings.fallbacks?.[key] ?? []);
  }

  function refusal(model: Model): string | null {
    if (role === 'pictures_model') {
      return model.sees === true ? null : copy.cannotSeePictures;
    }
    if (slot !== 'model') {
      const primary = settings[role];
      if (model.id === primary || chain(role).some((mid, at) => mid === model.id && at !== slot)) return copy.chosen;
      if (primary && isLocalModel(primary) !== isLocalModel(model.id)) return isLocalModel(primary) ? copy.localOnlyTag : copy.cloudOnlyTag;
    }
    if (role === 'lead_model' && (model.tool_calls === false || (model.context_tokens != null && model.context_tokens < 65_536))) return copy.chatNeeds;
    return null;
  }

  function routeState(model: string, key: RoleRowKey): string {
    if (!model) return '—';
    const fact = factFor(model);
    if (key === 'pictures_model' && fact && fact.sees !== true) return copy.cannotSeePictures;
    if (key === 'lead_model' && (fact?.tool_calls === false || (fact?.context_tokens != null && fact.context_tokens < 65_536))) return copy.chatNeeds;
    if (isAccount(model)) return plans.canAssign(model) ? copy.connected : plans.loading(model) ? '—' : copy.needsLogin;
    if (!connections) return '—';
    const source = model.split('/', 1)[0]!;
    if (isLocalModel(model)) return connections.local.some(([runner]) => runner === source) ? copy.connected : copy.notRunning;
    if (source === customProvider) return settings.custom_server ? copy.connected : copy.needsAddress;
    return connections.keys.includes(source) ? copy.connected : copy.needsKey;
  }

  async function loadAiConnections() {
    try { aiConnections = await wb.client.call('ai_connections', {}); } catch { aiConnections = []; }
  }

  async function loadConnections() {
    void loadAiConnections();
    try { connections = await wb.client.call('model_connections', {}); } catch { connections = null; }
  }

  let recommendedPictureModel = $derived(
    role === 'pictures_model' && slot === 'model' ? pictureReaderFor(aiConnections, provider) : null,
  );

  function chooseModel(value: string) {
    if (!plans.canAssign(value)) return;
    void closePicker();
    if (role === 'pictures_model') {
      if (value === (settings.pictures_model ?? '')) return;
      void save({ pictures_model: value });
      return;
    }
    if (slot === 'model') {
      if (value === settings[role]) return;
      void save({ [role]: value, fallbacks: fallbacksFor(settings.fallbacks, { [role]: value }) });
    } else {
      const next = [...chain(role)];
      next[slot] = value;
      void save({ fallbacks: { ...settings.fallbacks, [role]: [...new Set(next.filter(Boolean))] } });
    }
  }

  function removeFallback(key: RoleRowKey, index: number) {
    if (key === 'pictures_model') return;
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
    try { wb.took(await task()); saved = true; }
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

  async function openPicker(next: RoleRowKey, target: 'model' | 0 | 1 = 'model') {
    role = next;
    slot = next === 'pictures_model' ? 'model' : target;
    const primary = roleValue(next);
    const current = slot === 'model' ? primary : chain(next)[slot] ?? primary;
    provider = (current.includes('/') && current.split('/')[0]) || provider;
    compactionDraft = settings.compaction?.lead_model ? String(settings.compaction.lead_model / 1000) : '';
    picking = true;
    if (next === 'pictures_model') void loadAiConnections();
    await tick();
    document.getElementById(pickerHeading)?.focus();
  }

  async function usePlan(pid: string) {
    provider = pid;
    if (mode === 'models') picking = true;
    await tick();
    const plan = plans.of(pid);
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
    await save({ translation: change, compact_short_batches: compact });
    if (tuningDraft === next) tuningDraft = null;
  }

  function addSkipMod(event: SubmitEvent) {
    event.preventDefault();
    const mod = newSkipMod.trim().toLowerCase();
    if (!mod || tuning.translation.skip_mods.includes(mod)) { newSkipMod = ''; return; }
    newSkipMod = '';
    void tune({ skip_mods: [...tuning.translation.skip_mods, mod] });
  }

  function removeSkipMod(mod: string) {
    void tune({ skip_mods: tuning.translation.skip_mods.filter((item) => item !== mod) });
  }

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
  {#if mode === 'settings'}
    <section class="plate plate-pad" aria-labelledby={`${id}-general`}>
      <div class="section-heading">
        <h3 id={`${id}-general`}>{copy.general}</h3>
        {@render status()}
      </div>

      <label class="general-row">
        <span>{wb.text.language}</span>
        <select class="select-input" value={pendingGeneral?.ui_locale ?? settings.ui_locale} disabled={busy}
          onchange={(event) => changeGeneral({ ui_locale: event.currentTarget.value as Settings['ui_locale'] })}>
          {#each Object.entries(locales) as [code, label] (code)}<option value={code}>{label}</option>{/each}
        </select>
      </label>

      <div class="general-row">
        <span>{f.appearance}</span>
        <div class="chip-row" role="radiogroup" aria-label={f.appearance}>
          {#each themeChoices as choice (choice)}
            <button type="button" role="radio" aria-checked={theme.mode === choice}
              class={['chip-btn', { 'is-active': theme.mode === choice }]}
              onclick={() => { theme.set(choice); void wb.saveSettingsPatch({ theme: choice }); }}>
              {choice === 'dark' ? f.themeDark : choice === 'light' ? f.themeLight : f.themeSystem}
            </button>
          {/each}
        </div>
      </div>

      {@render toggle('auto-apply', f.setAutoApply, pendingGeneral?.auto_apply ?? settings.auto_apply,
        () => changeGeneral({ auto_apply: !settings.auto_apply }), null)}
      {@render toggle('notify', f.setNotify, pendingGeneral?.notify ?? settings.notify, () => changeGeneral({ notify: !settings.notify }), null)}
    </section>
    {@render saveProblem()}

  {:else if mode === 'ai'}
    <section class="plate plate-pad" aria-labelledby={`${id}-accounts`} {@attach watchAccounts}>
      <div class="section-heading">
        <Cable size={16} strokeWidth={1.6} aria-hidden="true" />
        <h3 id={`${id}-accounts`}>{copy.accounts}</h3>
        {@render status()}
      </div>
      <div class="account-rows">
        {#each [plans.chatgpt, plans.codex] as plan (plan.provider)}
          <ProviderAccounts {wb} {plan} owner={signInOwner} active={provider.trim() === plan.provider} disabled={busy}
            onPick={() => usePlan(plan.provider)} onCodex={codexInstead} />
        {/each}
        {#if plans.claude.account && plans.claude.account !== 'unavailable'}
          <ClaudeCodeAccount {wb} claude={plans.claude} owner={signInOwner} active={provider.trim() === plans.claude.provider}
            disabled={busy} onPick={() => usePlan(plans.claude.provider)} />
        {/if}
      </div>
    </section>

    <section class="plate plate-pad" aria-label={wb.text.apiKey}>
      <div class="section-heading">
        <h3>{wb.text.apiKey} · {wb.text.customServer}</h3>
      </div>
      <Provider {wb} {plans} bind:provider method="api" disabled={busy} />
    </section>

    {#if settings.approved_chat_models.length > 0}
      <section class="plate plate-pad" aria-labelledby={`${id}-approvals`}>
        <div class="section-heading">
          <MessageSquare size={16} strokeWidth={1.6} aria-hidden="true" />
          <h3 id={`${id}-approvals`}>{copy.approvals}</h3>
          <span class="pill">{wb.number(settings.approved_chat_models.length)}</span>
        </div>
        <ul class="approvals">
          {#each settings.approved_chat_models as model (model)}
            <li>
              <span class="approved"><strong>{named(model)}</strong><small>{providerName(model)}</small></span>
              <button class="btn btn-sm btn-ghost" type="button" disabled={busy}
                onclick={() => save({ approved_chat_models: settings.approved_chat_models.filter((item) => item !== model) })}>
                {copy.revoke}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
    {@render saveProblem()}

  {:else if mode === 'models'}
    <section class="plate plate-pad" aria-labelledby={`${id}-roles`} {@attach watchAccounts} {@attach () => { void loadConnections(); }}>
      <div class="section-heading">
        <SlidersHorizontal size={16} strokeWidth={1.6} aria-hidden="true" />
        <h3 id={`${id}-roles`}>{copy.roles}</h3>
        <span class="pill">{wb.number(shownRoles.length)}</span>
        {@render status()}
      </div>

      <div class="presets" role="group" aria-label={copy.presets}>
        {#each builtIns as preset (preset)}
          <button class="chip-btn" type="button" disabled={busy} onclick={() => applyPreset({ built_in: preset })}>
            {preset === 'cheap' ? copy.cheap : preset === 'balanced' ? copy.balanced : preset === 'quality' ? copy.quality : copy.localOnly}
          </button>
        {/each}
        {#each Object.keys(settings.presets ?? {}) as name (name)}
          <span class="saved-preset">
            <button class="chip-btn" type="button" disabled={busy} onclick={() => applyPreset({ saved: name })}>{name}</button>
            <button class="icon-control quiet" type="button" aria-label={`${copy.deletePreset}: ${name}`} disabled={busy}
              onclick={() => command(() => wb.client.call('delete_model_preset', { name }))}>
              <X size={14} aria-hidden="true" />
            </button>
          </span>
        {/each}
        <form class="save-preset" onsubmit={(event) => {
          event.preventDefault();
          const name = presetName.trim();
          if (name) void command(() => wb.client.call('save_model_preset', { name })).then(() => { presetName = ''; });
        }}>
          <input class="field" aria-label={copy.presetName} placeholder={copy.presetName} maxlength="40" bind:value={presetName} disabled={busy} />
          <button class="btn btn-sm btn-secondary" type="submit" disabled={busy || !presetName.trim()}>{copy.savePreset}</button>
        </form>
        {#if kept}<small role="status">{fmt(copy.presetKept, { n: wb.number(kept) })}</small>{/if}
      </div>

      <div class={['role-inspector', { picking }]}>
        <div class="role-table-wrap">
          <table class="role-table">
            <thead>
              <tr>
                <th>{copy.roles}</th>
                <th>{wb.text.provider}</th>
                <th>{copy.model}</th>
                <th class="num col-hide-sm">{columns[0]}</th>
                <th class="num col-hide-sm">{columns[1]}</th>
                <th class="col-hide-sm">{copy.fallback}</th>
                <th>{copy.status}</th>
              </tr>
            </thead>
            <tbody>
              {#each shownRoles as key (key)}
                {@const value = roleValue(key)}
                {@const fact = value ? factFor(value) : undefined}
                {@const onDevice = isLocalModel(value)}
                {@const stand = chain(key)}
                <tr class={{ active: picking && role === key }}>
                  <th scope="row">{roleTitle(key)}</th>
                  <td>{value ? providerName(value) : '—'}</td>
                  <td>
                    <button class="model-trigger" type="button" id={`${id}-${key}`} aria-expanded={picking && role === key}
                      disabled={busy} onclick={() => picking && role === key ? closePicker() : openPicker(key)}>
                      <span>{value ? named(value) : emptyRoleLabel(key)}</span>
                      <ChevronRight size={14} />
                    </button>
                  </td>
                  <td class="num col-hide-sm">{!value ? '—' : fact?.context_tokens == null ? '—' : wb.number(fact.context_tokens)}</td>
                  <td class="num col-hide-sm">
                    {#if value}
                      {#if onDevice}{usd.format(0)} · {copy.local}
                      {:else if fact?.input_usd_per_m == null || fact.output_usd_per_m == null}—
                      {:else}{usd.format(fact.input_usd_per_m)} / {usd.format(fact.output_usd_per_m)}{/if}
                    {:else}—{/if}
                  </td>
                  <td class="fallbacks col-hide-sm" title={stand.join('\n') || undefined}>{stand.length ? stand.map(named).join(' · ') : '—'}</td>
                  <td class={['state', { ok: routeState(value, key) === copy.connected }]}>{routeState(value, key)}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>

        {#if picking}
          <section class="picker" id={`${id}-inspector`} aria-labelledby={pickerHeading}>
            <header>
              <h4 id={pickerHeading} tabindex="-1">{roleTitle(role)} · {slot === 'model' ? copy.model : copy.fallbackSlot.replace('{n}', wb.number(slot + 1))}</h4>
              <button type="button" class="icon-control quiet" aria-label={wb.text.close} onclick={closePicker}><X size={16} /></button>
            </header>
            {#if role !== 'pictures_model' && roleValue(role)}
              <div class="slots" role="group" aria-label={copy.fallback}>
                <button class="chip-btn" type="button" aria-pressed={slot === 'model'} onclick={() => openPicker(role)}>{copy.model}</button>
                {#each chain(role) as fallback, index (fallback)}
                  <span class="saved-preset">
                    <button class="chip-btn" type="button" aria-pressed={slot === index} title={fallback}
                      onclick={() => openPicker(role, index === 0 ? 0 : 1)}>{copy.fallbackSlot.replace('{n}', wb.number(index + 1))} · {named(fallback)}</button>
                    <button class="icon-control quiet" type="button" aria-label={`${copy.removeFallback}: ${named(fallback)}`} disabled={busy}
                      onclick={() => removeFallback(role, index)}><X size={14} /></button>
                  </span>
                {/each}
                {#if chain(role).length < 2}
                  <button class="chip-btn" type="button" aria-pressed={slot === chain(role).length}
                    onclick={() => openPicker(role, chain(role).length === 0 ? 0 : 1)}>{copy.addFallback}</button>
                {/if}
              </div>
            {/if}
            {#if role === 'lead_model' && slot === 'model'}
              <div class="general-row compaction">
                <span>{copy.compaction}</span>
                <span class="tuning-controls">
                  <select class="select-input" value={settings.compaction?.lead_model ? 'tokens' : 'auto'} disabled={busy}
                    onchange={(event) => setCompaction(event.currentTarget.value === 'auto' ? null : 100_000)}>
                    <option value="auto" disabled={windowUnknown}>{copy.compactionAuto}{windowUnknown ? ` · ${copy.windowUnknown}` : ''}</option>
                    <option value="tokens">{copy.compactionTokens}</option>
                  </select>
                  {#if settings.compaction?.lead_model}
                    <input class="field tokens" type="number" min="8" max="1000" step="1" aria-label={`${copy.compaction} · ${copy.compactionUnit}`}
                      bind:value={compactionDraft} disabled={busy}
                      onchange={() => { const k = Math.round(Number(compactionDraft)); if (k >= 8 && k <= 1000) setCompaction(k * 1000); }} />
                    <small>{copy.compactionUnit}</small>
                  {/if}
                </span>
              </div>
            {/if}
            <Provider {wb} {plans} bind:provider {columns} disabled={busy} selected={slot === 'model' ? roleValue(role) : chain(role)[slot]}
              use={slot === 'model' && role !== 'pictures_model' ? roleUse(role) : null}
              recommended={recommendedPictureModel ? { id: recommendedPictureModel, label: copy.recommendedPicture } : null}
              onChoose={chooseModel} unavailable={refusal} />
            {#if slot === 'model' && roleValue(role)}
              <button class="btn btn-sm btn-ghost" type="button" disabled={busy} onclick={() => chooseModel('')}>
                {emptyRoleLabel(role)}
              </button>
            {/if}
          </section>
        {/if}
      </div>

      <ModelEfforts {wb} rows={effortRows} loading={lookingUp} name={named} disabled={busy} choose={chooseEffort} />
    </section>
    {@render saveProblem()}

  {:else if mode === 'translation'}
    {@const chosen = tuning.translation}
    <section class="plate plate-pad" aria-labelledby={`${id}-tuning`}>
      <div class="section-heading">
        <h3 id={`${id}-tuning`}>{copy.newJobs}</h3>
        {@render status()}
        <button class="btn btn-sm btn-ghost" type="button" disabled={isDefaultTuning(tuning)} onclick={() => tune(translationDefaults, compactDefault)}>
          {copy.reset}
        </button>
      </div>

      <div class="general-row">
        <span>{copy.budget}<small>${wb.number(limits.budget_usd[0])}–${wb.number(limits.budget_usd[1])}</small></span>
        <span class="tuning-controls">
          <label class="check-label"><input type="checkbox" checked={chosen.budget_usd === null}
            onchange={(event) => tune({ budget_usd: event.currentTarget.checked ? null : fixedBudget })} />{copy.estimateBudget}</label>
          {@render stepper('budget_usd', copy.budget, chosen.budget_usd ?? fixedBudget, chosen.budget_usd === null)}
        </span>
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
        <select class="select-input" value={chosen.speech_level} onchange={(event) => tune({ speech_level: event.currentTarget.value as SpeechLevel })}>
          {#each speechLevels as level (level)}<option value={level}>{copy[level]}</option>{/each}
        </select>
      </label>

      <label class="general-row"><span>{copy.termStyle}</span>
        <select class="select-input" value={chosen.term_style} onchange={(event) => tune({ term_style: event.currentTarget.value as TermStyle })}>
          {#each termStyles as style (style)}<option value={style}>{copy[style]}</option>{/each}
        </select>
      </label>

      {@render toggle('auto-resume', copy.autoResume, chosen.auto_resume, () => tune({ auto_resume: !chosen.auto_resume }), null)}
      {@render toggle('slow', copy.slow, chosen.slow, () => tune({ slow: !chosen.slow }), copy.slowNote)}
      {@render toggle('names', copy.namesFirst, chosen.use_graph, () => tune({ use_graph: !chosen.use_graph }), null)}
      {@render toggle('memory', copy.memory, !chosen.no_tm, () => tune({ no_tm: !chosen.no_tm }), null)}
      {@render toggle('curate', copy.curateTerms, chosen.curate_terms, () => tune({ curate_terms: !chosen.curate_terms }), null)}
      {@render toggle('questions', copy.termQuestions, chosen.term_questions, () => tune({ term_questions: !chosen.term_questions }), null)}
      {@render toggle('previous', copy.reusePrevious, chosen.reuse_previous, () => tune({ reuse_previous: !chosen.reuse_previous }), null)}
      {@render toggle('compact', copy.compact, tuning.compact_short_batches, () => tune({}, !tuning.compact_short_batches),
        copy.compactFact.replace('{n}', wb.number(2 * chosen.batch_size)))}
      {@render toggle('existing', copy.findExisting, existingDraft ?? settings.check_existing, flipExisting, null)}
    </section>

    <section class="plate plate-pad" aria-labelledby={`${id}-skip-mods`}>
      <div class="section-heading">
        <h3 id={`${id}-skip-mods`}>{copy.skipMods}</h3>
        <span class="pill">{wb.number(chosen.skip_mods.length)}</span>
      </div>
      <form class="skip-form" onsubmit={addSkipMod}>
        <input class="text-input mono" bind:value={newSkipMod} placeholder={copy.modId} aria-label={copy.modId} autocomplete="off" spellcheck="false" />
        <button type="submit" class="btn btn-sm btn-secondary" disabled={!newSkipMod.trim()}>
          <Plus size={15} aria-hidden="true" />{copy.addMod}
        </button>
      </form>
      {#if chosen.skip_mods.length > 0}
        <div class="chip-row">
          {#each chosen.skip_mods as mod (mod)}
            <span class="pill mono">
              {mod}
              <button type="button" class="mod-del" aria-label={`${copy.removeMod}: ${mod}`} onclick={() => removeSkipMod(mod)}>
                <X size={13} aria-hidden="true" />
              </button>
            </span>
          {/each}
        </div>
      {/if}
    </section>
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
    <button id={`${id}-${name}`} type="button" class="switch-btn" role="switch" aria-label={label}
      aria-describedby={detail ? `${id}-${name}-detail` : undefined} aria-checked={on} onclick={flip}></button>
  </div>
{/snippet}

{#snippet saveProblem()}
  {#if problem !== null}
    <div role="alert" class="notice-box is-danger">
      <div class="notice-box-body">
        <strong class="notice-box-title">{problem.startsWith('pictures-blind:') ? copy.cannotSeePictures : (accountCause(wb.text, problem) ?? copy.saveError)}</strong>
        <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{errorDetail(problem)}</pre></details>
      </div>
    </div>
  {/if}
{/snippet}

<style>
  .preferences { display: flex; flex-direction: column; min-width: 0; gap: 16px; container-type: inline-size; }
  .section-heading, .feedback, .picker header { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .section-heading { margin-bottom: 12px; color: var(--cream); }
  .section-heading h3 { margin: 0; color: var(--fg); font-weight: 650; font-size: var(--fs-md); }
  .section-heading .feedback { margin-inline-start: auto; }
  .feedback, small { color: var(--fg-muted); font-size: var(--fs-xs); }
  .tuning-controls { display: flex; flex: none; align-items: center; gap: 12px; flex-wrap: wrap; }
  .tuning-controls .check-label { align-items: center; min-height: 40px; color: var(--fg-2); cursor: pointer; font-size: var(--fs-sm); }
  .tuning-controls .check-label input { margin-top: 0; }

  .presets, .slots { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin-bottom: 12px; }
  .saved-preset { display: inline-flex; align-items: center; }
  .save-preset { display: inline-flex; gap: 6px; margin-inline-start: auto; }
  .save-preset .field { width: 10rem; }

  .role-inspector { position: relative; min-width: 0; }
  .role-table-wrap { overflow-x: auto; border: 1px solid var(--line-soft); border-radius: var(--radius-card); background: var(--bg); }
  .role-table { width: 100%; border-collapse: collapse; font-size: var(--fs-sm); }
  .role-table th, .role-table td { text-align: start; padding: 10px 12px; border-bottom: 1px solid var(--line-soft); vertical-align: middle; }
  .role-table thead th { background: var(--bg-deep); font-size: var(--fs-xs); font-weight: 600; color: var(--fg-muted); white-space: nowrap; }
  .role-table tbody th[scope='row'], .role-table tbody td:last-child { white-space: nowrap; }
  .role-table tbody tr:last-child > * { border-bottom: none; }
  .role-table tr.active { background: var(--surface-2); }
  .role-table .num { text-align: end; font-variant-numeric: tabular-nums; color: var(--fg-muted); font-size: var(--fs-xs); white-space: nowrap; }
  .fallbacks, .state { color: var(--fg-muted); font-size: var(--fs-xs); }
  .state.ok { color: var(--ok); font-weight: 600; }

  .model-trigger {
    width: 100%;
    min-width: 140px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
    min-height: 40px;
    border: 1px solid var(--line);
    border-radius: var(--radius-control);
    padding: 4px 10px;
    background: var(--bg-deep);
    color: var(--fg);
  }
  .model-trigger span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .model-trigger :global(svg) { flex: none; transform: rotate(90deg); }
  .model-trigger[aria-expanded='true'] { border-color: var(--cream); }

  .picker {
    position: absolute;
    inset: 0 0 auto auto;
    z-index: 5;
    min-width: 0;
    min-height: 100%;
    width: min(480px, 100%);
    padding: 16px;
    display: grid;
    align-content: start;
    gap: 12px;
    background: var(--surface);
    border: 1px solid var(--line-strong);
    border-radius: var(--radius-stage);
    box-shadow: var(--shadow-pop);
  }
  .picker header { justify-content: space-between; }
  h4 { margin: 0; font-size: var(--fs-base); font-weight: 650; }
  .compaction .tokens { width: 5.5rem; }

  .approvals { list-style: none; margin: 0; padding: 0; }
  .approvals li { display: flex; align-items: center; justify-content: space-between; gap: 12px; min-height: 48px; padding: 6px 0; border-top: 1px solid var(--line-soft); }
  .approvals li:first-child { border-top: none; }
  .approved { display: grid; min-width: 0; overflow-wrap: anywhere; }
  .approved strong { font-size: var(--fs-sm); font-weight: 600; }
  .account-rows { display: flex; flex-direction: column; gap: 12px; }

  .general-row { display: flex; justify-content: space-between; align-items: center; gap: 12px; min-height: 50px; padding: 8px 0; border-top: 1px solid var(--line-soft); flex-wrap: wrap; }
  .general-row:first-of-type { border-top: none; }
  .general-row > span, .general-row > label { min-width: 0; font-size: var(--fs-sm); color: var(--fg); }
  .general-row small { display: block; margin-top: 2px; }

  .skip-form { display: flex; gap: 8px; margin-bottom: 10px; }
  .skip-form .text-input { flex: 1; min-height: 40px; }
  .mod-del { display: inline-grid; place-items: center; width: 22px; height: 22px; border-radius: var(--radius-full); color: var(--fg-muted); }
  .mod-del:hover { color: var(--danger); background: var(--danger-soft); }

  @container (max-width: 720px) {
    .col-hide-sm { display: none; }
  }
</style>
