<script lang="ts">
  import { ArrowLeft, ArrowRight, Check, Plus, RefreshCw } from '@lucide/svelte';
  import { onMount, tick, untrack } from 'svelte';
  import type { ModelRole, Settings } from './ipc';
  import ModelEfforts from './ModelEfforts.svelte';
  import { effortPatch, selectedEfforts, unavailableEffort, type EffortChoice, type EffortDrafts } from './modelEfforts';
  import Notice from './Notice.svelte';
  import { PlanConnections } from './plans.svelte';
  import { accountProviders, chatgptProvider, isAccount, isLocalModel, isLocalProvider, localProviders, modelName, providerName, providerNames, recommendedFor } from './providers';
  import { fallbacksFor } from './roleChains';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { SetupCatalog } from './setupCatalog.svelte';
  import SetupConnections from './SetupConnections.svelte';
  import { setupCopy } from './setupCopy';
  import SetupFirst from './SetupFirst.svelte';
  import SetupLogin from './SetupLogin.svelte';
  import SetupModels from './SetupModels.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const headingId = $props.id();
  const plans = untrack(() => new PlanConnections(wb.client));
  const catalog = untrack(() => new SetupCatalog(wb.client));
  const initial = untrack(() => wb.settings?.translate_model.split('/')[0] ?? '');
  let selected = $state(providerNames.has(initial) ? initial : '');
  let step = $state(0);
  let heading = $state<HTMLHeadingElement>();
  let scroll = $state<HTMLDivElement>();
  let lead = $state(untrack(() => wb.settings?.lead_model ?? ''));
  let translation = $state(untrack(() => wb.settings?.translate_model ?? ''));
  let offered = $state('');
  // Only a first setup fills the roles it does not ask for: reopened, it leaves them as they are.
  const firstRun = untrack(() => !wb.settings?.translate_model);
  /** What this setup filled in by itself: saving again here decides those roles anew. */
  let filled: ModelRole[] = [];
  let effortEdits = $state<EffortDrafts>({});
  let source = $state<'example' | 'own'>(untrack(() => wb.folder && !wb.example ? 'own' : 'example'));
  let copy = $derived(setupCopy[wb.locale]);
  let labels = $derived([wb.text.connection, copy.login, wb.text.models, wb.text.firstTranslation]);
  let provider = $derived.by(() => {
    if (selected) return selected;
    // An organization's bill is for the person to choose.
    for (const [id] of accountProviders) if (plans.of(id)?.account === 'connected' && !(id === plans.claude.provider && plans.claude.billed)) return id;
    for (const [id] of localProviders) {
      const probe = catalog.states.get(id);
      if (probe?.state === 'ready' && probe.models.length) return id;
    }
    return wb.client.kind === 'native' ? chatgptProvider : localProviders[0][0];
  });
  let name = $derived(providerName(provider));
  // A local runner has nothing to sign in to, so its setup skips the login step.
  let needsLogin = $derived(!isLocalProvider(provider));
  let stages = $derived(labels.map((label, index) => ({ label, index })).filter(({ index }) => index !== 1 || needsLogin));
  let title = $derived(step !== 1 ? labels[step] : isAccount(provider) ? `${name} · ${copy.login}` : `${name} · ${wb.text.apiKey}`);
  // On a login step, its sign-in button is the screen's one primary action.
  let signInFirst = $derived.by(() => {
    const plan = plans.of(provider);
    return step === 1 && !!plan && !plan.action && (plan.account === 'signed_out' || plan.account === 'needs_consent' || plan.account === 'expired');
  });
  let refreshing = $derived(localProviders.some(([id]) => catalog.states.get(id)?.state === 'checking') ||
    plans.all.some(plan => !plan.account && !plan.accountError));
  let selectedIds = $derived([translation, lead]);
  function listed(id: string) {
    if (isAccount(id)) return plans.find(id);
    const probe = catalog.states.get(id.split('/', 1)[0]!);
    return probe?.state === 'ready' ? probe.models.find(item => item.id === id) : undefined;
  }
  // Local list endpoints may return names only; exact-model facts carry the runtime capabilities.
  const listedLevels = (id: string) => isLocalProvider(id.split('/', 1)[0]!) ? undefined : listed(id)?.efforts;
  const facts = selectedModelFacts(untrack(() => wb.client), () => step === 2 ? selectedIds.filter(id => id && !listedLevels(id)) : []);
  const lookingUp = (id: string) => isAccount(id) ? plans.loading(id) : !listedLevels(id) && facts.loading;
  const named = (id: string) => modelName(id, listed(id) ?? facts.find(id));
  let savedEfforts: Settings['model_efforts'] = $derived(wb.settings?.model_efforts ?? {});
  let effortRows = $derived(selectedEfforts(selectedIds, savedEfforts, effortEdits, id => listedLevels(id) ?? facts.find(id)?.efforts));
  let effortChanges = $derived(effortPatch(savedEfforts, effortRows));
  let canSave = $derived(!!translation && plans.canAssign(translation) && plans.canAssign(lead) && !effortRows.some(unavailableEffort));
  function editEffort(id: string, value: EffortChoice) {
    if (value === (savedEfforts[id] ?? '')) delete effortEdits[id];
    else effortEdits[id] = value;
  }
  let busy = $derived(wb.attaching || wb.scanning || wb.savingSettings);
  let mounted = true;
  onMount(() => {
    const stop = plans.mount();
    for (const [id] of localProviders) void catalog.load(id);
    return () => { mounted = false; stop(); catalog.close(); };
  });

  function refresh() {
    for (const [id] of localProviders) void catalog.load(id, true);
    plans.refresh();
  }
  function choose(id: string) {
    if (id !== provider && !translation.startsWith(`${id}/`)) translation = wb.settings?.translate_model.startsWith(`${id}/`) ? wb.settings.translate_model : '';
    // A chat model the step itself filled in goes with the provider it was suggested for.
    if (id !== provider && offered && lead === offered) lead = offered = '';
    selected = id;
  }
  /** On a first setup, the model moru suggests for reviews among the translation model's provider's. */
  function suggestedReview(): string | undefined {
    if (!firstRun || (wb.settings?.review_model && !filled.includes('review_model'))) return;
    const source = translation.split('/', 1)[0]!;
    const probe = catalog.states.get(source);
    return recommendedFor(plans.of(source)?.models ?? (probe?.state === 'ready' ? probe.models : []), 'review_model')?.id;
  }
  async function go(next: number) {
    if (busy || step === next) return;
    if (step === 0) {
      selected = provider;
      void catalog.load(provider);
    }
    step = next;
    await tick();
    if (step !== next || !mounted) return;
    if (scroll) scroll.scrollTop = 0;
    heading?.focus({ preventScroll: true });
  }
  const forward = () => go(step === 0 && !needsLogin ? 2 : step + 1);
  const back = () => go(step === 2 && !needsLogin ? 0 : step - 1);
  async function saveModels() {
    if (!canSave || busy || !wb.settings || !effortChanges) return;
    const settings = wb.settings;
    const review = suggestedReview();
    const roles: Partial<Record<ModelRole, string>> = {
      lead_model: lead, translate_model: translation, ...Object.fromEntries(filled.map(role => [role, ''])), ...(review && { review_model: review }),
    };
    try {
      if (lead !== settings.lead_model || translation !== settings.translate_model || effortChanges.model_efforts || filled.length || review) {
        await wb.saveSettingsPatch({
          ...roles, ...effortChanges,
          // As in settings, a role's fallbacks stay on its model's side and never repeat it.
          fallbacks: fallbacksFor(settings.fallbacks, roles),
        });
        effortEdits = {};
      }
      filled = review ? ['review_model'] : [];
      // Setup asks only for chat and translation; 균형 fills the roles still empty, but never sends
      // work a local model would do to a provider: terms and review follow translation, summaries chat.
      const fill = !firstRun ? [] : (['terms_model', 'review_model', 'review_merge_model', 'summarize_model'] as const)
        .filter(role => !wb.settings?.[role] && (role === 'summarize_model' ? !!lead && !isLocalModel(lead) : !isLocalModel(translation)));
      if (fill.length) {
        const result = await wb.client.call('apply_model_preset', { preset: { built_in: 'balanced' }, roles: [...fill] });
        wb.settings = result.settings;
        filled.push(...fill.filter(role => !result.kept.includes(role)));
      }
      if (mounted) await go(3);
    } catch (error) { wb.notify('error', error); }
  }
  async function checkPack() {
    if (busy || (source === 'own' && (!wb.folder || wb.example))) return;
    if (source === 'example' && !await wb.attach(true)) return;
    if (!mounted) return;
    wb.dismissSetup();
    await wb.scanSelected();
  }
</script>

<div class="setup-grid">
  <aside class="setup-rail" aria-label={wb.text.setup}>
    <ol class="stages" role="list">
      {#each stages as { label, index }, position (index)}
        <li class={{ complete: index < step }} aria-current={index === step ? 'step' : undefined}>
          <span class="step-number" aria-hidden="true">{#if index < step}<Check size={12} strokeWidth={2} />{:else}{wb.number(position + 1)}{/if}</span>
          <span>{label}
            {#if index < step && index === 0}<small>{name}</small>
            {:else if index < step && index === 1}<small>{wb.account?.name || wb.text.anonymous}</small>
            {:else if index < step && index === 2}<small title={translation}>{named(translation)}</small>{/if}
          </span>
        </li>
      {/each}
    </ol>
    <button type="button" class="later" disabled={busy} onclick={() => wb.dismissSetup()}>{step === 3 ? copy.skipTutorial : wb.text.later}</button>
  </aside>
  <main class="setup-main" aria-labelledby={headingId}>
    <div class="setup-scroll pane-scroll" bind:this={scroll}>
      <h1 id={headingId} tabindex="-1" bind:this={heading}>{title}</h1>
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
      {#if step === 0}
        <SetupConnections {wb} {provider} {plans} {catalog} {choose} login={() => go(1)} />
      {:else if step === 1}
        <SetupLogin {wb} {provider} {plans} {catalog} {choose} />
      {:else if step === 2}
        <ModelEfforts {wb} rows={effortRows} loading={lookingUp} name={named} disabled={busy} choose={editEffort} />
        <SetupModels {wb} {provider} {plans} {catalog} bind:lead bind:translation bind:offered disabled={busy} />
      {:else}
        <SetupFirst {wb} bind:source />
      {/if}
    </div>
    <footer>
      {#if !step}<button class="control quiet" type="button" disabled={refreshing} onclick={refresh}><RefreshCw size={15} aria-hidden="true" />{copy.findAgain}</button>
      {:else}<button class="control quiet" type="button" disabled={busy} onclick={back}><ArrowLeft size={15} aria-hidden="true" />{wb.text.previous}</button>{/if}
      {#if step === 2}<button class="control quiet add" type="button" disabled={busy} onclick={() => go(0)}><Plus size={14} aria-hidden="true" />{copy.addKey}</button>{/if}
      {#if step === 0}<button class="control primary advance" type="button" onclick={forward}>{copy.continueWith.replace('{name}', name)}<ArrowRight size={15} aria-hidden="true" /></button>
      {:else if step === 1}<button class={['control advance', { primary: !signInFirst }]} type="button" disabled={busy} onclick={forward}>{wb.account ? wb.text.next : copy.continueWithout}<ArrowRight size={15} aria-hidden="true" /></button>
      {:else if step === 2}<button class="control primary advance" type="button" disabled={!canSave || busy} onclick={saveModels}>{busy ? wb.text.saving : copy.useModels}<ArrowRight size={15} aria-hidden="true" /></button>
      {:else}<button class="control primary advance" type="button" disabled={busy || (source === 'own' && (!wb.folder || wb.example))} onclick={checkPack}>{source === 'example' ? wb.text.chooseExample : copy.openSelected}<ArrowRight size={15} aria-hidden="true" /></button>{/if}
    </footer>
  </main>
</div>

<style>
  .setup-grid { display:grid; grid-template-columns:248px minmax(0,1fr); min-width:0; min-height:0; }
  .setup-rail { display:flex; flex-direction:column; overflow:auto; padding:32px 16px 20px; border-inline-end:1px solid var(--line-soft); background:var(--bg-deep); }
  .stages { display:grid; gap:2px; padding:0; margin:0; list-style:none; }
  .stages li { display:grid; grid-template-columns:22px minmax(0,1fr); align-items:start; gap:12px; padding:8px 12px; min-height:40px; color:var(--fg-muted); font-size:var(--text-sm); line-height:1.5; border-radius:var(--radius-control); }
  .stages li > span + span { padding-top:1px; min-width:0; }
  .stages [aria-current] { background:var(--surface); color:var(--fg); }
  .step-number { width:24px; height:24px; display:grid; place-items:center; border:1px solid var(--line); border-radius:50%; color:var(--fg-muted); font-size:var(--text-2xs); font-variant-numeric:tabular-nums; }
  .stages [aria-current] .step-number { border-color:var(--cream); color:var(--cream); }
  .complete .step-number { background:var(--sage-soft); color:var(--ok); border-color:transparent; }
  .stages small { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; font-size:var(--text-xs); color:var(--fg-muted); }
  .later { margin-top:auto; align-self:start; min-height:44px; padding:12px; font-size:var(--text-xs); color:var(--fg-muted); text-decoration:underline; }
  .setup-main { --gutter:48px; display:grid; grid-template-rows:minmax(0,1fr) auto; min-width:0; min-height:0; }
  .setup-scroll { overflow:auto; padding:32px var(--gutter) 24px; }
  h1 { margin:0 0 24px; font-size:var(--text-2xl); font-weight:700; line-height:var(--leading-tight); letter-spacing:var(--tracking-display); }
  h1:focus { outline:none; }
  footer { display:flex; align-items:center; gap:12px; border-top:1px solid var(--line-soft); padding:16px var(--gutter); }
  footer .control { min-height:36px; }
  .advance { margin-inline-start:auto; } .setup-scroll :global(.notice) { margin-bottom:12px; }
  @media (max-width:1080px) { .setup-grid { grid-template-columns:180px minmax(0,1fr); } .setup-main { --gutter:24px; } }
  @media (max-width:850px) { .setup-grid { grid-template-columns:152px minmax(0,1fr); } .setup-rail { padding-inline:8px; } .setup-main { --gutter:18px; } .setup-scroll { padding-top:22px; } footer { gap:4px; padding-block:10px; } }
  @media (max-width:640px) { .setup-grid { grid-template-columns:minmax(0,1fr); grid-template-rows:auto minmax(0,1fr); } .setup-rail { flex-direction:row; align-items:center; padding:6px; } .stages { flex:1; grid-auto-flow:column; grid-auto-columns:minmax(0,1fr); } .stages li { padding:4px; gap:3px; grid-template-columns:1fr; justify-items:center; text-align:center; font-size:var(--text-xs); } .stages small, .add { display:none; } .later { padding:4px; margin:0; } }
</style>
