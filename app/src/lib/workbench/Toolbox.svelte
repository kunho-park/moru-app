<script lang="ts">
  import { ArrowUpRight, Search } from '@lucide/svelte';
  import { onMount, tick } from 'svelte';
  import { basename, errorDetail, type Model } from './ipc';
  import { chatgptProvider, localProviders, publicProviders } from './providers';
  import type { WorkbenchState } from './state.svelte';
  import { groups, toolboxCopy, toolGroup } from './toolboxCopy';
  import {
    availableJobs, chosenJob, cliArgument, cliName, confirmation, disabledReason, initialDraft, isPath, isResuming,
    jsonShape, needsJobSource, numberBounds, patternLimit, refreshesJobs, required, secretKind, streams, validate,
    type ToolContext, type ToolDraft, type ToolEvent, type ToolField, type ToolResult, type ToolSpec, type ToolStream,
  } from './toolboxForm';
  import Window from './Window.svelte';

  let { wb, close }: { wb: WorkbenchState; close: () => void } = $props();
  const uid = $props.id();
  const categories = ['all', ...groups] as const;
  type Category = typeof categories[number];
  type PlanModels = { state: 'idle' | 'loading' | 'error' } | { state: 'ready'; items: Model[] };
  type Problem = { title: string; detail?: string };
  const previewLimit = 64 * 1024;
  const freshOutput = () => ({ stdout: '', stderr: '', clipped: { stdout: false, stderr: false } });

  let culture = $derived(toolboxCopy(wb.locale));
  let t = $derived(culture.text);
  let context: ToolContext = $derived({
    native: wb.client.kind === 'native', preview: wb.previewBuild, webOrigin: wb.webOrigin, folder: wb.folder,
    source: wb.pair.source, target: wb.pair.target, translateModel: wb.settings?.translate_model ?? '',
    leadModel: wb.settings?.lead_model ?? '', reviewModel: wb.settings?.review_model ?? '',
    jobs: wb.jobs, selectedJob: wb.job, liveId: wb.liveId,
  });
  let catalogue = $state.raw<ToolSpec[] | null>(null);
  let loading = $state(false);
  let catalogueProblem = $state<Problem | null>(null);
  let search = $state('');
  let category = $state<Category>('all');
  let composing = false;
  let compositionEnded = -Infinity;
  let focusedId = $state<string | null>(null);
  let selectedId = $state<string | null>(null);
  let selected = $derived(catalogue?.find(({ id }) => id === selectedId) ?? null);
  let draft: ToolDraft = $state({ text: {}, flags: {}, paths: {}, multi: {}, stdin: '', confirmed: false });
  let rowId = 0;
  let choosing = $state<string | null>(null);
  let openingClaude = $state(false);
  let planModels = $state.raw<PlanModels>({ state: 'idle' });
  let planRequest = 0;
  let problem = $state<Problem | null>(null);
  let refreshFailed = $state(false);
  let runningId = $state<string | null>(null);
  let cancelRequested = $state(false);
  let reportId = $state<string | null>(null);
  let result = $state.raw<ToolResult | null>(null);
  let output = $state(freshOutput());
  let streamChoice = $state<ToolStream | null>(null);
  let stream: ToolStream = $derived(streamChoice ?? (!output.stdout && output.stderr ? 'stderr' : 'stdout'));
  let outputAction = $state<'copy' | 'save' | null>(null);
  let outputNote = $state<string | null>(null);
  let locked = $derived(Boolean(runningId || choosing || openingClaude || outputAction));
  let check = $derived(selected ? validate(selected, draft, context) : null);
  let provider = $derived(draft.text.provider?.trim() ?? '');
  let isPlanChat = $derived(selectedId === 'llm chat' && provider === chatgptProvider);
  let issue = $derived(isPlanChat && (planModels.state !== 'ready' || !planModels.items.some(({ id }) => id === draft.text.model))
    ? { key: 'listModel', field: 'model' } as const : check?.issue);
  let consent = $derived(selected ? confirmation(selected.id, draft, context) : null);
  let secret = $derived(selected ? secretKind(selected, draft, context) : null);
  let job = $derived(selected ? chosenJob(selected.id, draft, context) : null);
  let jobs = $derived(selected ? availableJobs(selected.id, context) : []);
  let resume = $derived(selected ? isResuming(selected.id, draft) : false);
  let externalJobs = $derived(Boolean(draft.paths.data_dir));
  let transient = $derived(selectedId === 'auth login');
  let accountOutcome = $derived.by(() => {
    if (!result || (selectedId !== 'auth login' && selectedId !== 'auth logout')) return null;
    for (const line of output.stdout.split('\n')) {
      if (!line.startsWith('{')) continue;
      try {
        const event: unknown = JSON.parse(line);
        if (typeof event !== 'object' || event === null || !('status' in event)) continue;
        switch (event.status) {
          case 'connected': return wb.text.chatGptConnected;
          case 'needs_consent': return wb.text.chatGptNeedsConsent;
          case 'signed_out': return wb.text.signedOut;
          case 'unavailable': return wb.text.chatGptUnavailable;
          case 'key_saved': return wb.text.keySaved;
          case 'no_key': return t.keyRemoved;
        }
      } catch { /* A partial diagnostic is still available in the raw stream. */ }
    }
    return null;
  });

  const normalize = (value: string) => value.normalize('NFKC').toLocaleLowerCase();
  let matches = $derived.by(() => {
    const words = normalize(search).trim().split(/\s+/).filter(Boolean);
    return (catalogue ?? []).filter((spec) => {
      const group = toolGroup(spec.id);
      if (category !== 'all' && group !== category) return false;
      if (!words.length) return true;
      const haystack = normalize([culture.name(spec.id), culture.category(group), cliName(spec.id), spec.about].join(' '));
      return words.every((word) => haystack.includes(word));
    });
  });
  let sections = $derived(groups.map(group => ({ group, items: matches.filter(({ id }) => toolGroup(id) === group) })));
  let visibleIds = $derived(sections.flatMap(({ items }) => items.map(({ id }) => id)));
  let tabbableId = $derived([focusedId, selectedId, visibleIds[0]].find((id) => Boolean(id && visibleIds.includes(id))));

  let providers = $derived.by(() => {
    const changingAccount = selectedId === 'auth login' || selectedId === 'auth logout';
    const options: { id: string; label: string; disabled: boolean }[] = [
      { id: chatgptProvider, label: wb.text.chatGptPlan, disabled: selectedId !== 'auth status' && !context.native },
      ...publicProviders.map(([id, name]) => ({
        id, label: id === 'anthropic' ? 'Claude API (Anthropic)' : name,
        disabled: selectedId !== 'auth status' && !context.native,
      })),
      ...localProviders.map(([id, label]) => ({ id, label, disabled: changingAccount })),
    ];
    if (selectedId === 'llm chat') options.push({ id: 'custom', label: t.customProvider, disabled: false });
    if (selectedId === 'auth status') options.push({ id: 'claude', label: t.claudeWeb, disabled: false });
    if (provider && !options.some(({ id }) => id === provider)) options.push({ id: provider, label: provider, disabled: true });
    return options;
  });

  onMount(() => {
    void load();
    void tick().then(() => document.getElementById(`${uid}-search`)?.focus());
  });

  async function load() {
    if (loading || wb.client.kind === 'offline') return;
    loading = true;
    catalogueProblem = null;
    try {
      catalogue = await wb.client.call('toolbox_catalog', {});
      selectTool(catalogue.find(({ id }) => id === 'scan') ?? catalogue[0] ?? null);
    } catch (error) {
      catalogueProblem = { title: t.loadError, detail: errorDetail(error) };
    } finally { loading = false; }
  }

  function clearOutput() {
    reportId = null;
    result = null;
    output = freshOutput();
    streamChoice = null;
    outputNote = null;
  }

  function selectTool(spec: ToolSpec | null) {
    if (locked || selectedId === spec?.id) return;
    selectedId = spec?.id ?? null;
    focusedId = selectedId;
    planRequest += 1;
    planModels = { state: 'idle' };
    draft = initialDraft(spec, context);
    problem = null;
    refreshFailed = false;
    clearOutput();
  }

  function touch() {
    draft.confirmed = false;
    if (problem) problem = null;
    if (transient && reportId) clearOutput();
  }

  function changeText(name: string, value: string) {
    if (name === 'provider' && selectedId === 'llm chat' && value !== provider) {
      draft.text.model = '';
      planRequest += 1;
      planModels = { state: 'idle' };
    }
    if ((name === 'provider' || name === 'base_url') && selected?.stdin === 'secret') draft.stdin = '';
    if (name === 'provider' && value !== chatgptProvider) draft.flags.no_browser = false;
    if (name === 'provider' && (value === chatgptProvider || localProviders.some(([id]) => id === value))) draft.flags.api_key = false;
    if ((name === 'job' || name === 'resume') && draft.text[name] !== value) {
      delete draft.paths.modpack_root;
      if (name === 'resume') {
        delete draft.paths.modpack;
        delete draft.paths.mock;
      }
    }
    draft.text[name] = value;
    touch();
  }

  function changeFlag(name: string, value: boolean) {
    draft.flags[name] = value;
    if (name === 'token_stdin' && !value) draft.stdin = '';
    touch();
  }

  function updatePath(name: string, path: ToolDraft['paths'][string] | null) {
    if (name === 'data_dir') {
      delete draft.text.job;
      delete draft.text.resume;
      delete draft.paths.modpack_root;
    }
    if (path) draft.paths[name] = path;
    else delete draft.paths[name];
    touch();
  }

  async function pick(field: ToolField, asFolder?: boolean) {
    if (!selectedId || locked) return;
    const id = selectedId;
    choosing = field.name;
    problem = null;
    try {
      const path = await wb.client.call('toolbox_pick', { id, field: field.name, asFolder });
      if (path && id === selectedId) updatePath(field.name, path);
    } catch (error) { problem = { title: t.pathError, detail: errorDetail(error) }; }
    finally { choosing = null; }
  }

  async function openClaude() {
    if (!context.native || locked) return;
    openingClaude = true;
    problem = null;
    try { await wb.client.call('open_provider_page', { page: 'claude' }); }
    catch { problem = { title: wb.text.providerPageError }; }
    finally { openingClaude = false; }
  }

  async function loadPlanModels() {
    if (locked || !isPlanChat || !context.native || planModels.state === 'loading') return;
    const request = ++planRequest;
    planModels = { state: 'loading' };
    try {
      const prefix = `${chatgptProvider}/`;
      const models = await wb.client.call('model_catalog', { provider: chatgptProvider, query: '' });
      if (request !== planRequest) return;
      planModels = { state: 'ready', items: models.filter(({ id }) => id.startsWith(prefix))
        .map(({ id, name }) => ({ id: id.slice(prefix.length), name })) };
    } catch {
      if (request === planRequest) planModels = { state: 'error' };
    }
  }

  function focusTool(id: string | undefined) {
    if (!id) return;
    focusedId = id;
    document.getElementById(`${uid}-tool-${id.replaceAll(' ', '-')}`)?.focus();
  }

  function searchKeys(event: KeyboardEvent) {
    if (locked || composing || event.isComposing || event.keyCode === 229 || performance.now() - compositionEnded < 30) return;
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault();
      focusTool(event.key === 'ArrowDown' ? visibleIds[0] : visibleIds.at(-1));
    } else if (event.key === 'Enter') {
      const first = catalogue?.find(({ id }) => id === visibleIds[0]);
      if (!first) return;
      event.preventDefault();
      selectTool(first);
      focusTool(first.id);
    } else if (event.key === 'Escape' && search) {
      event.preventDefault();
      search = '';
    }
  }

  function categoryKeys(event: KeyboardEvent, index: number) {
    if (event.isComposing || event.keyCode === 229) return;
    const length = categories.length;
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? length - 1 : event.key === 'ArrowRight' ? (index + 1) % length :
      event.key === 'ArrowLeft' ? (index + length - 1) % length : null;
    if (next === null) return;
    event.preventDefault();
    const value = categories[next];
    if (!value) return;
    category = value;
    document.getElementById(`${uid}-category-${value}`)?.focus();
  }

  function toolKeys(event: KeyboardEvent, id: string) {
    if (event.isComposing || event.keyCode === 229) return;
    const length = visibleIds.length;
    if (!length) return;
    const index = visibleIds.indexOf(id);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? length - 1 : event.key === 'ArrowDown' ? (index + 1) % length :
      event.key === 'ArrowUp' ? (index + length - 1) % length : null;
    if (next === null) return;
    event.preventDefault();
    focusTool(visibleIds[next]);
  }

  function append(runId: string, event: ToolEvent) {
    if (runId !== reportId || output.clipped[event.stream]) return;
    const room = previewLimit - output[event.stream].length;
    if (room > 0) {
      let prefix = event.text.slice(0, room);
      // Keep a Unicode surrogate pair intact at the preview boundary.
      if (event.text.length > room && /[\uD800-\uDBFF]$/.test(prefix)) prefix = prefix.slice(0, -1);
      output[event.stream] += prefix;
    }
    if (event.text.length > room) output.clipped[event.stream] = true;
  }

  async function run() {
    if (!selected || locked || !check || check.issue || issue || (consent && !draft.confirmed)) return;
    const { values, stdin } = check;
    const id = selected.id;
    const refresh = refreshesJobs(id, draft);
    const hadSecret = Boolean(stdin && selected.stdin === 'secret');
    const runId = crypto.randomUUID();
    clearOutput();
    runningId = reportId = runId;
    cancelRequested = false;
    refreshFailed = false;
    problem = null;
    draft.confirmed = false;
    draft.stdin = '';
    void tick().then(() => document.getElementById(`${uid}-stop`)?.focus());
    try {
      result = await wb.client.call('toolbox_run', { runId, id, values, stdin }, (event) => append(runId, event));
    } catch (error) {
      problem = hadSecret ? { title: t.secretError } : { title: t.runError, detail: errorDetail(error) };
    } finally {
      cancelRequested = false;
      if (refresh) {
        try {
          const workspace = await wb.client.call('workspace_state', {});
          wb.jobs = workspace.jobs.toSorted((a, b) => b.updated_ms - a.updated_ms);
        } catch { refreshFailed = true; }
      }
      runningId = null;
    }
  }

  async function cancel() {
    if (!runningId || result || cancelRequested) return;
    const runId = runningId;
    cancelRequested = true;
    try { await wb.client.call('toolbox_cancel', { runId }); }
    catch (error) {
      if (runningId !== runId || result) return;
      cancelRequested = false;
      problem = { title: t.cancelError, detail: errorDetail(error) };
    }
  }

  async function copyOutput() {
    if (outputAction || !output[stream]) return;
    outputAction = 'copy';
    outputNote = null;
    try {
      await navigator.clipboard.writeText(output[stream]);
      outputNote = t.copied;
    } catch { outputNote = t.copyError; }
    finally { outputAction = null; }
  }

  async function saveOutput() {
    if (locked || !reportId || transient || !output[stream]) return;
    outputAction = 'save';
    outputNote = null;
    try {
      const saved = await wb.client.call('toolbox_save', { runId: reportId, stream });
      if (saved) outputNote = `${t.saved}: ${saved}`;
    } catch (error) { problem = { title: t.saveError, detail: errorDetail(error) }; }
    finally { outputAction = null; }
  }

  function pathHint(field: ToolField) {
    if (field.kind === 'output_folder') return t.freshFolder;
    if (field.kind === 'save_file') return field.name === 'session' ? t.sessionFile : t.freshFile;
    if (field.name === 'cache_dir') return t.cacheFolder;
    if (field.name === 'data_dir') return t.currentData;
    if ((field.name === 'modpack' || field.name === 'modpack_root') && needsJobSource(selectedId ?? '', draft, context)) return t.resumePath;
    if (field.name === 'modpack' && context.folder && !draft.paths.modpack) return `${t.useAttached}: ${context.folder}`;
    if (field.name === 'mock' && resume && job?.is_mock) return t.resumeMock;
    return null;
  }
</script>

<Window title={wb.text.toolbox} closeLabel={wb.text.close} {close} {locked} width={1000}>
  <div class="toolbox">
    <section class="stack browse" aria-label={wb.text.toolbox}>
      <label class="field-label search-label" for={`${uid}-search`}>
        <span class="sr-only">{t.search}</span><Search size={16} strokeWidth={1.5} />
        <input id={`${uid}-search`} class="field" type="search" placeholder={t.search} autocomplete="off" spellcheck={false}
          bind:value={search} aria-controls={catalogue?.length ? `${uid}-list` : undefined} disabled={locked || wb.client.kind === 'offline'}
          oncompositionstart={() => { composing = true; }}
          oncompositionend={() => { composing = false; compositionEnded = performance.now(); }} onkeydown={searchKeys} />
      </label>
      {#if wb.client.kind === 'offline'}
        <p class="detail-text" role="status">{t.offlineHost}</p>
      {:else if catalogueProblem}
        {@render problemDetails(catalogueProblem)}
        <button type="button" class="control" onclick={load}>{t.retry}</button>
      {:else if loading || !catalogue}
        <p class="detail-text" role="status">{t.loading}</p>
      {:else if !catalogue.length}
        <p class="detail-text" role="status">{t.empty}</p>
      {:else}
        <div class="categories" role="group" aria-label={t.filters}>
          {#each categories as key, index (key)}
            <button id={`${uid}-category-${key}`} type="button" aria-pressed={category === key} tabindex={category === key ? 0 : -1}
              disabled={locked} onclick={() => category = key} onkeydown={(event) => categoryKeys(event, index)}>{culture.category(key)}</button>
          {/each}
        </div>
        {#if !matches.length}
          <p class="detail-text" role="status">{t.noMatches}</p>
          <button type="button" class="control" disabled={locked}
            onclick={() => { category = 'all'; search = ''; document.getElementById(`${uid}-search`)?.focus(); }}>{t.clearFilter}</button>
        {/if}
        <div id={`${uid}-list`} class="tool-list pane-scroll">
          {#each sections as { group, items } (group)}
            {#if items.length}
              <section aria-labelledby={`${uid}-group-${group}`}>
                <h3 id={`${uid}-group-${group}`}>{culture.category(group)} <span class="subtle">{wb.number(items.length)}</span></h3>
                <ul>
                  {#each items as spec (spec.id)}
                    <li><button id={`${uid}-tool-${spec.id.replaceAll(' ', '-')}`} type="button" tabindex={tabbableId === spec.id ? 0 : -1}
                      aria-pressed={selectedId === spec.id} disabled={locked} onclick={() => selectTool(spec)}
                      onfocus={() => focusedId = spec.id} onkeydown={(event) => toolKeys(event, spec.id)}>
                      <span>{culture.name(spec.id)}</span><code class="mono subtle">{spec.id}</code>
                    </button></li>
                  {/each}
                </ul>
              </section>
            {/if}
          {/each}
        </div>
      {/if}
    </section>

    {#if selected}
      {#key selected.id}
        <section class="stack operation" aria-labelledby={`${uid}-operation`}>
          <header>
            <h3 id={`${uid}-operation`}>{culture.name(selected.id)}</h3>
            <code class="mono subtle">{cliName(selected.id)}</code>
          </header>
          <fieldset class="form-fields" disabled={locked} aria-labelledby={`${uid}-operation`}>
            {#each selected.fields as field (field.name)}
              {@render renderField(selected, field)}
            {/each}
            {#if selected.stdin === 'json'}
              <label class="field-label" for={`${uid}-stdin`}>
                <span>{t.jsonInput} <small class="required-mark">{t.required}</small></span>
                <textarea id={`${uid}-stdin`} class="field mono" rows="5" spellcheck={false} autocomplete="off" aria-required="true"
                  aria-describedby={`${uid}-stdin-hint${issue?.field === 'stdin' && !locked ? ` ${uid}-validation` : ''}`}
                  aria-invalid={issue?.field === 'stdin' && issue.key !== 'missing' || undefined}
                  value={draft.stdin} oninput={(event) => { draft.stdin = event.currentTarget.value; touch(); }}></textarea>
                <code class="mono subtle" id={`${uid}-stdin-hint`}>{jsonShape(selected.id)}</code>
              </label>
            {:else if secret}
              <label class="field-label" for={`${uid}-stdin`}>
                <span>{t[secret]} {#if secret !== 'runKeyInput'}<small class="required-mark">{t.required}</small>{/if}</span>
                <input id={`${uid}-stdin`} class="field" type="password" autocomplete="off" autocapitalize="off" spellcheck={false}
                  aria-required={secret !== 'runKeyInput'} aria-describedby={`${uid}-secret-hint${issue?.field === 'stdin' && !locked ? ` ${uid}-validation` : ''}`}
                  aria-invalid={issue?.field === 'stdin' && issue.key !== 'missing' || undefined}
                  value={draft.stdin} oninput={(event) => { draft.stdin = event.currentTarget.value; touch(); }} />
                <span class="detail-text" id={`${uid}-secret-hint`}>{secret === 'apiKeyInput' ? t.keychain : t.noSecretSave}</span>
              </label>
            {:else if !selected.fields.length}
              <p class="detail-text">{t.noOptions}</p>
            {/if}
            {#if selected.id === 'auth login'}
              <div class="route">
                {#if provider === chatgptProvider}<p class="detail-text">{wb.text.chatGptPlanInfo}</p>{/if}
                {#if provider === 'anthropic'}<p class="detail-text">{wb.text.claudeApiBilling}</p>{/if}
                <button type="button" class="control quiet" disabled={!context.native} onclick={openClaude}>
                  {wb.text.claudeOfficialSignIn}<ArrowUpRight size={14} strokeWidth={1.5} />
                </button>
                <p class="detail-text">{wb.text.claudeOfficialOnly}</p>
              </div>
            {:else if selected.id === 'llm chat'}
              {#if provider === chatgptProvider}<p class="detail-text">{wb.text.chatGptPlanInfo}</p>
              {:else if provider === 'anthropic'}<p class="detail-text">{wb.text.claudeApiBilling}</p>{/if}
            {:else if selected.id === 'publish' && !secret}
              <p class="detail-text">{t.publishAnonymous}</p>
            {/if}
            {#if resume && job}
              <p class="factline mono">{job.source} → {job.target} · {job.model}{job.is_mock ? ` · ${t.scripted}` : ''}</p>
            {:else if selected.id === 'review retranslate' && (context.reviewModel || job?.model)}
              <p class="factline">{culture.field(selected.id, 'model')} <code class="mono">{context.reviewModel || job?.model}</code></p>
            {/if}
            {#if consent}
              <label class="check-label consent"><input type="checkbox" bind:checked={draft.confirmed} /><span>{t[consent]}</span></label>
            {/if}
          </fieldset>
          <div class="run-row">
            {#if issue && !locked}
              <p class="detail-text validation" id={`${uid}-validation`}>
                {#if issue.field}<strong>{issue.field === 'stdin' ? (secret ? t[secret] : t.jsonInput) : culture.field(selected.id, issue.field)}</strong> · {/if}{t[issue.key]}
              </p>
            {/if}
            {#if runningId && !result}
              <button id={`${uid}-stop`} type="button" class="control" disabled={cancelRequested} onclick={cancel}>{cancelRequested ? t.stopping : t.stop}</button>
            {:else}
              <button type="button" class="control primary" disabled={locked || Boolean(issue) || Boolean(consent && !draft.confirmed)} onclick={run}>{t.run}</button>
            {/if}
          </div>
          {#if problem}{@render problemDetails(problem)}{/if}
          {#if refreshFailed}<p class="detail-text warning-text" role="status">{t.refreshError}</p>{/if}

          {#if reportId}
            <section class="stack output" aria-labelledby={`${uid}-output`}>
              <div class="output-header">
                <h4 id={`${uid}-output`}>{t.output}</h4>
                <div class="factline" role="status">
                  {#if result}
                    <strong class={{ 'danger-text': result.exit_code !== 0 }}>
                      {result.exit_code === 0 ? t.finished : result.exit_code === 130 ? t.stopped : result.exit_code === 124 ? t.timedOut : t.failed}
                    </strong><span>{t.exit} <code class="mono">{result.exit_code}</code></span>
                  {:else if runningId}<strong>{cancelRequested ? t.stopping : t.running}</strong>{/if}
                </div>
              </div>
              {#if accountOutcome}<p class="factline" role="status">{accountOutcome}</p>{/if}
              {#if result?.truncated}<p class="detail-text warning-text" role="status">{t.truncated}</p>{/if}
              <div class="actions stream-actions" role="group" aria-label={t.output}>
                {#each streams as choice (choice)}
                  <button type="button" class="control quiet" aria-pressed={stream === choice} disabled={outputAction !== null}
                    onclick={() => { streamChoice = choice; outputNote = null; }}>{t[choice]}</button>
                {/each}
              </div>
              {#if output[stream]}
                <textarea class="field mono transcript" aria-label={t[stream]} readonly spellcheck={false} rows="7" value={output[stream]}></textarea>
                {#if output.clipped[stream]}<p class="detail-text warning-text">{t.previewClipped}</p>{/if}
              {:else}<p class="detail-text">{runningId ? t.noOutput : t.emptyOutput}</p>{/if}
              <div class="actions">
                <button type="button" class="control" disabled={!output[stream] || outputAction !== null} onclick={copyOutput}>{t.copy}</button>
                {#if !transient}
                  <button type="button" class="control" disabled={locked || !output[stream]} onclick={saveOutput}>{t.save}</button>
                {/if}
              </div>
              {#if transient}<p class="detail-text">{t.transient}</p>{/if}
              {#if outputNote}<p class="detail-text location" role="status">{outputNote}</p>{/if}
            </section>
          {/if}

          <details class="detail-text cli">
            <summary>{t.cli}</summary>
            {#if selected.about && !selected.id.startsWith('auth ') && selected.id !== 'llm chat'}<p lang="en">{selected.about}</p>{/if}
            {#if selected.fields.length}
              <dl>
                {#each selected.fields as field (field.name)}
                  {@const arg = cliArgument(selected.id, field)}
                  <dt class="mono">{arg ?? culture.field(selected.id, field.name)}</dt>
                  <dd><span lang={arg ? 'en' : undefined}>{arg ? field.help : t.desktopOnly}</span>
                    {#if field.default}<span> · {t.defaultOption} <code class="mono">{field.default}</code></span>{/if}
                  </dd>
                {/each}
              </dl>
            {/if}
          </details>
        </section>
      {/key}
    {/if}
  </div>
</Window>

{#snippet problemDetails(value: Problem)}
  <div class="record-card stack" role="alert">
    <strong class="danger-text">{value.title}</strong>
    {#if value.detail}<details class="detail-text"><summary>{wb.text.raw}</summary><pre class="mono raw-error">{value.detail}</pre></details>{/if}
  </div>
{/snippet}

{#snippet renderField(spec: ToolSpec, field: ToolField)}
  {@const name = field.name}
  {@const key = `${uid}-field-${name}`}
  {@const label = culture.field(spec.id, name)}
  {@const disabled = disabledReason(spec.id, name, draft, context)}
  {@const must = required(spec, field, draft, context) && name !== 'replacement'}
  {@const options = field.choices}
  {@const knownJob = name === 'job' || name === 'resume'}
  {@const pathNote = isPath(field.kind) ? pathHint(field) : null}
  {@const bounds = numberBounds(spec.id, name)}
  {@const hint = disabled ? t[disabled] : pathNote ?? (knownJob && externalJobs ? t.externalJob :
    name === 'job' && !jobs.length ? t.jobEmpty : name === 'replacement' ? t.removeText : name === 'base_url' ? t.baseUrlHint : null)}
  {@const description = [hint && `${key}-hint`, issue?.field === name && !locked && `${uid}-validation`].filter(Boolean).join(' ') || undefined}
  {@const invalid = issue?.field === name && issue.key !== 'missing' || undefined}
  {@const value = draft.text[name] ?? ''}
  {#if field.kind === 'flag'}
    <div class="field-item">
      <label class="check-label" for={key}>
        <input id={key} type="checkbox" checked={disabled === 'portableOffline' || Boolean(draft.flags[name]) && !disabled}
          disabled={Boolean(disabled)} aria-describedby={description}
          onchange={(event) => changeFlag(name, event.currentTarget.checked)} /><span>{label}</span>
      </label>
      {#if hint}<p id={`${key}-hint`} class="detail-text">{hint}</p>{/if}
    </div>
  {:else if isPath(field.kind)}
    <div class="field-item" role="group" aria-labelledby={`${key}-label`} aria-describedby={description}>
      <span class="field-label inline-label" id={`${key}-label`}>{label} {#if must}<small class="required-mark">{t.required}</small>{/if}</span>
      {#if draft.paths[name]}<p class="factline mono location">{draft.paths[name].label}</p>{/if}
      <div class="actions">
        {#if field.kind === 'file_or_folder'}
          <button type="button" class="control" onclick={() => pick(field, false)}>{t.chooseFile}</button>
          <button type="button" class="control" onclick={() => pick(field, true)}>{t.chooseFolder}</button>
        {:else}
          <button type="button" class="control" disabled={Boolean(disabled)} onclick={() => pick(field)}>
            {field.kind === 'file' ? t.chooseFile : field.kind === 'save_file' ? t.chooseSave : field.kind === 'output_folder' ? t.chooseBase : t.chooseFolder}
          </button>
        {/if}
        {#if draft.paths[name] && !disabled}<button type="button" class="control quiet" onclick={() => updatePath(name, null)}>{t.clear}</button>{/if}
      </div>
      {#if hint}<p id={`${key}-hint`} class="detail-text">{hint}</p>{/if}
    </div>
  {:else if field.kind === 'multi_text'}
    <div class="field-item" role="group" aria-labelledby={`${key}-label`} aria-describedby={description}>
      <span class="field-label inline-label" id={`${key}-label`}>{label} {#if must}<small class="required-mark">{t.required}</small>{/if}</span>
      {#each draft.multi[name] ?? [] as row, index (row.id)}
        <div class="multi-row">
          <input id={`${key}-pattern-${row.id}`} class="field mono" aria-label={`${label} ${wb.number(index + 1)}`}
            value={row.value} spellcheck={false} autocomplete="off"
            oninput={(event) => { row.value = event.currentTarget.value; touch(); }} />
          <button type="button" class="control quiet" aria-label={`${t.remove} ${wb.number(index + 1)}`}
            onclick={async () => {
              const rows = (draft.multi[name] ?? []).filter(({ id }) => id !== row.id);
              draft.multi[name] = rows;
              const next = rows[index] ?? rows.at(-1);
              touch();
              await tick();
              document.getElementById(next ? `${key}-pattern-${next.id}` : `${key}-add`)?.focus();
            }}>{t.remove}</button>
        </div>
      {/each}
      <div class="actions">
        <button type="button" class="control" id={`${key}-add`} disabled={(draft.multi[name]?.length ?? 0) >= patternLimit}
          onclick={async () => {
            const id = ++rowId;
            draft.multi[name] = [...draft.multi[name] ?? [], { id, value: '' }];
            touch();
            await tick();
            document.getElementById(`${key}-pattern-${id}`)?.focus();
          }}>{t.add}</button>
        {#if (draft.multi[name]?.length ?? 0) >= patternLimit}<span role="status" class="detail-text">{t.maxPatterns}</span>{/if}
      </div>
    </div>
  {:else}
    <label class="field-label" for={key}>
      <span>{label} {#if must}<small class="required-mark">{t.required}</small>{/if}</span>
      {#if knownJob && !externalJobs}
        <select id={key} class="field" aria-required={must} aria-invalid={invalid} aria-describedby={description} value={value}
          disabled={name === 'job' && !jobs.length} onchange={(event) => changeText(name, event.currentTarget.value)}>
          <option value="">{name === 'resume' ? t.jobNew : t.jobChoose}</option>
          {#each jobs as item (item.id)}
            <option value={item.id}>{basename(item.modpack)} · {item.source} → {item.target} · {wb.text[wb.jobStatus(item)]}{item.is_mock ? ` · ${t.scripted}` : ''} · {item.id}</option>
          {/each}
        </select>
      {:else if name === 'provider' && spec.id !== 'llm models'}
        <select id={key} class="field" value={value} aria-required={must} aria-invalid={invalid} aria-describedby={description}
          onchange={(event) => changeText(name, event.currentTarget.value)}>
          <option value="">{must ? t.chooseProvider : t.choice}</option>
          {#each providers as option (option.id)}
            <option value={option.id} disabled={option.disabled}>{option.label} · {option.id}</option>
          {/each}
        </select>
      {:else if name === 'model' && isPlanChat}
        <select id={key} class="field" value={value} aria-required={must} aria-describedby={description}
          disabled={planModels.state !== 'ready' || !planModels.items.length} onchange={(event) => changeText(name, event.currentTarget.value)}>
          <option value="">{wb.text.chatGptModels}</option>
          {#if planModels.state === 'ready'}
            {#each planModels.items as model (model.id)}<option value={model.id}>{model.name} · {model.id}</option>{/each}
          {/if}
        </select>
        {#if planModels.state === 'loading'}<span class="detail-text" role="status">{wb.text.chatGptModelsLoading}</span>
        {:else if planModels.state === 'error'}<span class="detail-text danger-text" role="status">{wb.text.chatGptModelsError}</span>
        {:else if planModels.state === 'ready' && !planModels.items.length}<span class="detail-text" role="status">{t.noPlanModels}</span>{/if}
      {:else if options.length}
        <select id={key} class="field" disabled={Boolean(disabled)} value={disabled ? '' : value} aria-required={must} aria-invalid={invalid} aria-describedby={description}
          onchange={(event) => changeText(name, event.currentTarget.value)}>
          <option value="">{disabled ? '—' : field.default ? `${t.defaultOption} · ${culture.choice(field.default)}` : t.choice}</option>
          {#each options as option (option)}<option value={option}>{culture.choice(option)} · {option}</option>{/each}
        </select>
      {:else if ['prompt', 'system', 'text'].includes(name)}
        <textarea id={key} class="field" rows="3" aria-required={must} aria-invalid={invalid} aria-describedby={description} value={value}
          oninput={(event) => changeText(name, event.currentTarget.value)}></textarea>
      {:else}
        <input id={key} class="field" type="text" inputmode={field.kind === 'number' ? 'numeric' : name === 'web' || name === 'base_url' ? 'url' : undefined}
          aria-required={must} aria-invalid={invalid} aria-describedby={description} disabled={Boolean(disabled)}
          value={disabled ? (name === 'source' ? job?.source : name === 'target' ? job?.target : name === 'model' ? job?.model : '') : value}
          placeholder={name === 'web' && (spec.id === 'publish' || spec.id === 'glossary sync') ? (context.webOrigin ?? '') :
            knownJob ? t.jobId : disabled ? '' : field.default ?? ''}
          autocomplete="off" spellcheck={false} autocapitalize="off" oninput={(event) => changeText(name, event.currentTarget.value)} />
      {/if}
      {#if bounds && !disabled}<span class="detail-text mono">{wb.number(bounds[0])}–{wb.number(bounds[1])}</span>{/if}
      {#if hint}<span id={`${key}-hint`} class="detail-text">{hint}</span>{/if}
    </label>
    {#if name === 'model' && isPlanChat && (planModels.state === 'idle' || planModels.state === 'error' || planModels.state === 'ready' && !planModels.items.length)}
      <div><button type="button" class="control" onclick={loadPlanModels}>{planModels.state === 'error' ? t.retryModels : t.loadModels}</button></div>
    {/if}
  {/if}
{/snippet}

<style>
  .toolbox { display: grid; grid-template-columns: minmax(220px, 1fr) minmax(0, 2fr); align-items: start; gap: 20px; }
  .toolbox :is(button, input, textarea, select):focus-visible { outline: 2px solid var(--cream); outline-offset: 2px; }
  .browse { min-width: 0; }
  .search-label { position: relative; }
  .search-label :global(svg) { position: absolute; inset-inline-start: 9px; top: 11px; pointer-events: none; }
  .search-label input { width: 100%; min-height: 38px; padding-inline-start: 32px; }
  .categories { display: flex; flex-wrap: wrap; gap: 4px; }
  .categories button { min-height: 30px; border-radius: var(--radius-control); padding: 4px 8px; color: var(--fg-muted); }
  .categories button:hover { background: var(--surface-2); color: var(--fg); }
  .categories button[aria-pressed='true'] { background: var(--cream); color: var(--on-cream); }
  .tool-list { max-height: min(56vh, 590px); min-width: 0; padding: 2px 6px 2px 2px; }
  .tool-list section + section { margin-block-start: 12px; }
  .tool-list h3 { margin: 0; padding: 4px 8px; color: var(--fg-muted); font-size: var(--text-xs); font-weight: 600; }
  .tool-list ul { margin: 0; padding: 0; list-style: none; }
  .tool-list button { display: grid; gap: 0; width: 100%; min-height: 42px; padding: 4px 8px; border-radius: var(--radius-control); text-align: start; }
  .tool-list button:hover, .tool-list button[aria-pressed='true'] { background: var(--surface-2); }
  .tool-list button[aria-pressed='true'] { box-shadow: inset 2px 0 var(--cream); color: var(--cream); }
  .tool-list code { font-size: var(--text-2xs); }
  .operation { min-width: 0; border-inline-start: 1px solid var(--line); padding-inline-start: 20px; gap: 16px; }
  .operation h3 { margin: 0; font-size: var(--text-md); font-weight: 650; }
  .operation header code { font-size: var(--text-xs); }
  .form-fields { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 12px; min-width: 0; margin: 0; padding: 0; border: 0; }
  .form-fields > :is(.field-item, .check-label, .route, p), .field-label:has(textarea), .field-label:has(input[type='password']) { grid-column: 1 / -1; }
  .field-item { display: grid; gap: 4px; min-width: 0; }
  .inline-label { display: block; }
  .required-mark { color: var(--fg-muted); font-size: var(--text-2xs); margin-inline-start: 2px; }
  .route, .consent { padding: 8px; border: 1px solid var(--line); border-radius: var(--radius-control); }
  .multi-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 8px; }
  .run-row { display: flex; align-items: center; justify-content: flex-end; gap: 8px; }
  .run-row button { flex: none; }
  .validation { margin-inline-end: auto; }
  .output { border-block-start: 1px solid var(--line); padding-block-start: 12px; }
  .output-header { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 4px 12px; }
  .output-header h4 { font-size: var(--text-sm); font-weight: 650; }
  .output-header .danger-text { color: var(--danger); }
  .stream-actions button[aria-pressed='true'] { background: var(--surface-2); color: var(--cream); }
  textarea.field { resize: vertical; }
  .transcript { min-width: 0; width: 100%; min-height: 110px; font-size: var(--text-xs); }
  .location { overflow-wrap: anywhere; }
  .cli { border-block-start: 1px solid var(--line); padding-block-start: 8px; }
  .cli p, .cli dl { margin-block-start: 8px; }
  .cli dl { display: grid; grid-template-columns: minmax(100px, max-content) minmax(0, 1fr); gap: 4px 12px; }
  .cli dt { color: var(--fg-2); }
  @media (max-width: 700px) {
    .toolbox { grid-template-columns: minmax(0, 1fr); gap: 12px; }
    .tool-list { max-height: min(28vh, 210px); }
    .operation { border-inline-start: 0; padding-inline-start: 0; border-block-start: 1px solid var(--line); padding-block-start: 12px; }
  }
  @media (max-width: 480px) {
    .form-fields { grid-template-columns: minmax(0, 1fr); }
    .cli dl { grid-template-columns: minmax(0, 1fr); gap: 4px; }
    .cli dd { margin-block-end: 8px; }
  }
</style>
