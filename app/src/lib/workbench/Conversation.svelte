<script lang="ts">
  import { ArrowRight, ArrowUp, Check, Clock, Cpu, Ellipsis, FileText, Folder, FolderOpen, MessageSquare, Paperclip, Pause, Pencil, Trash, User, X } from '@lucide/svelte';
  import { createSubscriber } from 'svelte/reactivity';
  import { finishedCopy, workerCopy } from './workerCopy';
  import ReviewProposals from './ReviewProposals.svelte';
  import { isReviewRequest, reviewCopy } from './reviewCopy';
  import { tick, untrack } from 'svelte';
  import AnvilMark from './AnvilMark.svelte';
  import PackMark from './PackMark.svelte';
  import { launcherName, loaderLabel } from './launcherCopy';
  import { settingsCopy } from './settingsCopy';
  import { chatCopy } from './chatCopy';
  import ChatToolCard from './ChatToolCard.svelte';
  import Draft from './Draft.svelte';
  import CompletionShare from './CompletionShare.svelte';
  import ExistingCard from './ExistingCard.svelte';
  import FailedRetry from './FailedRetry.svelte';
  import HardcodedMods from './HardcodedMods.svelte';
  import StartControls from './StartControls.svelte';
  import WorkerActivity from './WorkerActivity.svelte';
  import Notice from './Notice.svelte';
  import { actions, commandDetail, matchCommands, resolveCommand, shortcuts, type Command } from './commands';
  import { shownPath } from './ipc';
  import { laneCopy } from './laneCopy';
  import { mapCause, mapText } from './mapCopy';
  import { isLocalProvider, modelName } from './providers';
  import { pace, reopens, reviewFigures, roughSeconds } from './runFigures';
  import { selectedModelFacts } from './selectedModelFacts.svelte';
  import { accountCause } from './signIn.svelte';
  import { termCopy } from './termCopy';
  import { proposalLine } from './termDesk';
  import { estimate, unpricedApi, jobName, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let message = $state('');
  let commandIndex = $state(-1);
  let menuClosed = $state(false);
  let composer: HTMLTextAreaElement;
  let scroll: HTMLDivElement;
  let composing = false;
  let compositionEnded = -Infinity;
  const byId = new Map(actions.map(action => [action[0], action]));
  let menu = $derived(menuClosed ? [] : matchCommands(message, wb.commands));
  let job = $derived(wb.job);
  let run = $derived(wb.run);
  let result = $derived(run?.result);
  let attached = $derived(wb.launchers?.instances.find(pack => pack.path === (job?.modpack ?? wb.folder)));

  let instance = $derived(job ? job.instance : wb.selectedInstance);
  let pack = $derived(job ? jobName(job) : instance?.name ?? attached?.name ?? wb.folderName);
  let loader = $derived(loaderLabel(instance?.loader ?? null, instance?.minecraft_version));
  let words = $derived(workerCopy(wb.locale));
  let finished = $derived(finishedCopy(wb.locale));
  let lanes = $derived(laneCopy(wb.locale));
  let proposals = $derived(job?.state === 'completed' ? proposalLine(job.term_proposals, termCopy(wb.locale), n => wb.number(n)) : null);
  const menuCopy = {ko:['작업 메뉴','인스턴스 폴더 열기','작업 이름 바꾸기','로그 저장'],en:['Job actions','Open instance folder','Rename job','Save log'],ja:['作業メニュー','インスタンスフォルダーを開く','作業名を変更','ログを保存'],'zh-CN':['任务菜单','打开实例文件夹','重命名任务','保存日志']};
  let labels = $derived(menuCopy[wb.locale]);
  let actionsMenu = $state<HTMLDetailsElement>(null!);
  let renameId = $state<string | null>(null);
  let newName = $state('');
  let renameField = $state<HTMLInputElement>();
  async function beginRename() {
    if (!job) return;
    actionsMenu.open = false;
    renameId = job.id; newName = jobName(job);
    await tick(); renameField?.select();
  }
  let chatModel = $derived(wb.settings?.lead_model ?? '');
  let translateModel = $derived(job?.model || wb.settings?.translate_model || '');
  // Local models go by their installed tag; API models by their catalog name.
  const facts = selectedModelFacts(untrack(() => wb.client), () => [chatModel, translateModel].filter(id => !isLocalProvider(id.split('/', 1)[0] ?? '')));
  let local = $derived(isLocalProvider(translateModel.split('/', 1)[0] ?? ''));
  const clock = createSubscriber(update => { const timer = setInterval(update,1000); return () => clearInterval(timer); });
  let pause = $derived(run?.pause ?? (job && wb.liveId !== job.id ? job.pause : null));
  // Ticks while the run is live or a provider limit counts down.
  let now = $derived.by(() => {
    if ((run?.started != null && run.ended == null) || (pause?.resume_at_ms ?? 0) > Date.now()) clock();
    return Date.now();
  });
  let elapsed = $derived(run?.started == null ? null : wb.elapsed(Math.max(0, Math.floor(((run.ended ?? now) - run.started) / 1000))));
  let preparing = $derived(run?.ended == null ? run?.preparing : null);
  let progressDone = $derived(preparing ? preparing.done : run?.done);
  let progressTotal = $derived(preparing ? preparing.total : run?.total);
  let figures = $derived(run && run === wb.live && run.ended == null && !run.pause && !preparing ? pace(run.paceFrom, run.done, run.total, now) : null);
  let rowsLeft = $derived(run && job?.state === 'paused' && run.total != null ? run.total - run.done : 0);
  let desk = $derived(job && wb.reviewDesk?.id === job.id ? wb.reviewDesk : null);
  // Review changes after the run count, not the run-end summary.
  let totals = $derived(desk?.loaded ? reviewFigures(desk.rows) : result
    ? { translated: result.stats.translated_entries, failed: result.stats.failed_entries, tm_hits: result.stats.tm_hits, previous: result.stats.previous_version ?? 0, pending: result.stats.pending_entries }
    : null);
  let failed = $derived(totals?.failed ?? run?.failures ?? 0);
  let reviewing = $derived(wb.pane === 'review' && !wb.inspectorCollapsed);
  let reviewText = $derived(reviewCopy(wb.locale));
  let shownPack = $derived(Boolean(job && wb.thread.entries.some(entry => entry.kind === 'user' && entry.pack?.path === job.modpack)));
  let requestIndex = $derived.by(() => {
    const entries = wb.thread.entries;
    if (reviewing) for (let i = entries.length - 1; i >= 0; --i) {
      const entry = entries[i];
      if (entry?.kind === 'user' && isReviewRequest(entry.text)) return i;
    }
    return -1;
  });
  let scan = $derived(run && wb.scan?.folder === job?.modpack && wb.scan?.source === job?.source && wb.scan?.target === job?.target ? wb.scan : null);
  // The current action — the start row, moru.gg's card in its place, or the resume row — is pinned
  // above the composer however much conversation comes before it.
  let existing = $derived(!job && wb.checked && wb.settings?.check_existing ? wb.existing.offer(wb.folder, wb.pair.target) : null);
  let draftAction = $derived(!job && Boolean(wb.checked?.pending) && !(wb.live && !wb.liveId));
  let jobAction = $derived(Boolean(job && !reviewing && ((job.is_mock && job.state === 'paused') || wb.canResume(job))));
  // A reply in flight holds the composer, except for the answer to the chat model's question.
  let blocked = $derived(wb.thread.inFlight && !wb.thread.asking);
  let waiting = $derived(blocked && !wb.thread.entries.some(entry => entry.kind === 'tool' && entry.card.status === 'running'));
  $effect(() => {
    const thread = wb.thread;
    const last = thread.entries.at(-1);
    if (!last) return;
    if (last.kind === 'tool') void [last.card.status, last.card.summary, last.card.answer];
    else if (last.kind !== 'stopped') last.text;
    untrack(() => {
      const nearEnd = scroll && scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 100;
      if (nearEnd || last.kind === 'user') void tick().then(() => { if (scroll) scroll.scrollTop = scroll.scrollHeight; });
    });
  });

  function send() {
    if (!message.trim() || (blocked && !message.startsWith('/'))) return;
    wb.submit(message);
    message = '';
    commandIndex = -1;
    menuClosed = false;
  }

  function selectCommand(command: Command) {
    message = '';
    commandIndex = -1;
    wb.doCommand(command);
  }

  function keydown(event: KeyboardEvent) {
    if (composing || event.isComposing || event.keyCode === 229 || performance.now() - compositionEnded < 30) return;
    if (menu.length && (event.key === 'ArrowDown' || event.key === 'ArrowUp')) {
      event.preventDefault();
      const delta = event.key === 'ArrowDown' ? 1 : -1;
      commandIndex = (commandIndex < 0 && delta < 0) ? menu.length - 1 : (commandIndex + delta + menu.length) % menu.length;
    } else if (menu.length && event.key === 'Escape') {
      event.preventDefault();
      menuClosed = true;
      commandIndex = -1;
    } else if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault();
      const selected = menu[commandIndex] ?? (menu.length === 1 ? menu[0] : undefined);
      if (selected) selectCommand(selected);
      // Several matches and no exact name: point at the first instead of failing.
      else if (menu.length > 1 && !resolveCommand(message, wb.commands)) commandIndex = 0;
      else send();
    }
  }
</script>

{#snippet attachment(card: { path: string; name: string })}
  <div class="attached-card" title={shownPath(card.path)}><Folder size={19} strokeWidth={1.5} /><span><b>{card.name}</b><small class="path-tail"><bdi>{shownPath(card.path)}</bdi></small></span></div>
{/snippet}
{#snippet reopen(at: number)}
  {@const when = reopens(at, now, wb.locale)}
  <time datetime={new Date(at).toISOString()}>{'at' in when ? when.at : when.in ? lanes.in.replace('{time}', wb.elapsed(when.in)) : lanes.now}</time>
{/snippet}
{#snippet turns(entries: typeof wb.thread.entries)}
  {#if entries.length}
    <section class="stack" role="log" aria-label={wb.text.messages}>
          {#each entries as entry (entry.id)}
            {#if entry.kind === 'tool'}
              <ChatToolCard {wb} card={entry.card} />
            {:else if entry.kind === 'stopped'}
              {@const chat = chatCopy(wb.locale)}
              <p class="factline" role="status"><X size={13} strokeWidth={1.5} aria-hidden="true" />{chat.statusCancelled} · {chat[entry.cause === 'left' ? 'stoppedLeft' : 'stoppedPack']}</p>
            {:else}
              <article class={['message', { 'user-message': entry.kind === 'user' }]}>
                <header>
                  {#if entry.kind === 'assistant'}<AnvilMark class="h-3.5 w-4 text-cream" />moru{:else}{wb.text.me}{/if}
                  <time datetime={new Date(entry.at).toISOString()}>{wb.time(entry.at)}</time>
                </header>
                <div class="bubble"><p>{entry.text}</p>{#if entry.pack}{@render attachment(entry.pack)}{/if}</div>
              </article>
            {/if}
          {/each}
    </section>
  {/if}
{/snippet}
<svelte:window onpointerdown={e => { if (actionsMenu?.open && e.target instanceof Node && !actionsMenu.contains(e.target)) actionsMenu.open = false; }} onkeydown={e => { if (e.key === 'Escape' && actionsMenu?.open) { actionsMenu.open = false; actionsMenu.querySelector('summary')?.focus(); } }} />
<main data-chat-state={job ? wb.jobStatus(job) : 'start'} class={['conversation flex min-h-0 min-w-0 flex-col', { reviewing }]} aria-label={wb.text.chat}>
  <header class="pack-header">
    {#if instance?.icon}<img class="header-icon" src={instance.icon} alt="" />{:else}<PackMark name={pack} />{/if}
    <div class="min-w-0 flex-1">
      <h1 class="truncate name-original" title={shownPath(job?.modpack ?? wb.folder ?? '') || undefined}>
        {job || wb.folder ? pack : wb.text.newJob}
      </h1>
      {#if reviewing && job}
        <p class="review-meta truncate">{[instance?.version, wb.text[wb.jobStatus(job)], reviewText.reviewing].filter(Boolean).join(' · ')}</p>
      {:else}
      <p class="factline truncate">
        {#if attached}<span>{launcherName(attached.launcher)}</span>{/if}
        {#if instance?.version}<span>{instance.version}</span>{/if}{#if loader}<span>{loader}</span>{/if}{#if instance?.minecraft_version}<span>MC {instance.minecraft_version}</span>{/if}
        {#if job}
          <span title={`${job.source} → ${job.target}`}>{wb.languagePair(job)}</span><span>{wb.text[wb.jobStatus(job)]}</span>
          {#if job.is_example}<span class="badge">{wb.text.example}</span>{/if}
          {#if job.is_mock}<span class="badge">{wb.text.mockJob}</span>{/if}
        {:else if wb.folder}
          <span title={`${wb.pair.source} → ${wb.pair.target}`}>{wb.languagePair(wb.pair)}</span>{#if wb.example}<span class="badge">{wb.text.example}</span>{/if}
        {:else}
          <span>{wb.text.noFolder}</span>
        {/if}
      </p>
      {/if}
    </div>
    {#if job || wb.folder}
      <button type="button" class="icon-control quiet" aria-label={labels[1]} title={labels[1]} disabled={job ? !job.can_open_instance : !wb.folder} onclick={() => wb.openInstanceFolder(job?.id ?? null)}><Folder size={16} /></button>
    {/if}
    {#if job}
      <details class="job-menu" bind:this={actionsMenu}>
        <summary class="icon-control quiet" aria-label={labels[0]} title={labels[0]}><Ellipsis size={17} /></summary>
        <div class="job-options">
          <button disabled={!job.can_open_instance} onclick={() => { actionsMenu.open = false; wb.openInstanceFolder(job!.id); }}><FolderOpen size={15} />{labels[1]}</button>
          <button onclick={beginRename}><Pencil size={15} />{labels[2]}</button>
          <button onclick={() => { actionsMenu.open = false; wb.saveJobLog(job!); }}><FileText size={15} />{labels[3]}</button>
          {#if wb.liveId === job.id}<button class="danger-text" disabled={!run?.canInterrupt || run.signal === 'cancel'} onclick={() => { actionsMenu.open = false; wb.open('cancel',job!.id); }}><X size={15} />{wb.text.cancelJob}</button>{/if}
          <button class="danger-text" disabled={!wb.jobDeletable(job) || wb.deleting} title={job.applied ? wb.text.appliedStatus : undefined} onclick={() => { actionsMenu.open = false; void wb.deleteJobs([job!.id]); }}><Trash size={15} />{wb.text.deleteJob}</button>
        </div>
      </details>
    {/if}
  </header>

  {#if job && renameId === job.id}
    <form class="rename-row" onsubmit={e => { e.preventDefault(); if (job && newName.trim()) { wb.renameJob(job.id,newName.trim()); renameId=null; } }}>
      <input class="field min-w-0 flex-1" bind:this={renameField} bind:value={newName} aria-label={labels[2]} onkeydown={e => { if (!e.isComposing && e.key === 'Escape') renameId=null; }} />
      <button class="control" disabled={!newName.trim()}>{wb.text.save}</button><button type="button" class="icon-control quiet" aria-label={wb.text.cancel} onclick={() => renameId=null}><X size={14}/></button>
    </form>
  {/if}
  <div class="pane-scroll flex-1" bind:this={scroll}>
    <div class="conversation-track stack">
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
      {#if !job || !reviewing}{@render turns(wb.thread.entries)}{/if}
      {#if waiting}<p class="factline" role="status">{wb.text.chatWaiting}</p>{/if}
      {#if !job}
        {#if !wb.folder && !wb.thread.entries.length}
          <div class="empty-mark">
            <button type="button" class="prompt-example" onclick={async () => { message = wb.text.examplePrompt; await tick(); composer.focus(); }}>
              <AnvilMark class="h-4 w-5 text-cream" /><span>“{wb.text.examplePrompt}”</span><ArrowRight size={14} strokeWidth={1.5} />
            </button>
          </div>
        {/if}
        <Draft {wb} />
        {#if wb.live?.preparing && !wb.liveId}<p class="factline" role="status">{words[wb.live.preparing.phase]}{#if wb.live.preparing.done != null && wb.live.preparing.total != null}{` · ${wb.number(wb.live.preparing.done)} / ${wb.number(wb.live.preparing.total)}`}{/if}</p>{/if}
      {:else}
        {#snippet steps()}
          <div class="timeline">
            <div><Check /><b>{wb.text.folder}</b><span>{instance?.name ?? pack}</span></div>
            {#if scan}<div><Check /><b>{wb.text.scanned}</b><span>{scan.map ? `${mapText(wb.locale).regions} ${wb.number(scan.map.regions)}` : `${wb.text.files} ${wb.number(scan.files)}`} · {wb.text.strings} {wb.number(scan.entries)}</span></div>{/if}
            {#if run?.total != null}<div><Check /><b>{wb.text.plan}</b><span>{wb.text.strings} {wb.number(run.total)}</span></div>{/if}
            {#snippet stageRow(stage: NonNullable<typeof run>['phases'][number])}
              {@const ms = stage.ended == null ? 0 : stage.ended - stage.started}
              <div class="phase-row">{#if stage.ended == null}<Clock />{:else if stage.stopped}<Pause />{:else}<Check />{/if}<b>{stage.ended != null && !stage.stopped ? finished[stage.phase] : words[stage.phase]}</b>{#if ms >= 1000}<small>{wb.elapsed(Math.round(ms / 1000))}</small>{/if}</div>
            {/snippet}
            {#if run && run.phases.length > 3}<details class="phase-history"><summary>{words.preflight} · {wb.number(run.phases.length-3)}</summary>{#each run.phases.slice(0,-3) as stage,i (i)}{@render stageRow(stage)}{/each}</details>{/if}
            {#each run?.phases.slice(-3) ?? [] as stage,i (i)}{@render stageRow(stage)}{/each}
          </div>
        {/snippet}
        {#if reviewing}
          <details class="prior-steps review-history">
            <summary>{reviewText.history} · {wb.text.preparing} → {wb.text.review}</summary>
            <div class="history-body">
              {@render turns(requestIndex < 0 ? wb.thread.entries : wb.thread.entries.slice(0,requestIndex))}
              {@render steps()}
            </div>
          </details>
          {#if requestIndex >= 0}{@render turns(wb.thread.entries.slice(requestIndex))}{/if}
          <div class="byline review-byline"><AnvilMark class="h-3.5 w-4 text-cream"/><span>moru</span>{#if wb.reviewDesk?.aiModel}<span class="truncate" title={wb.reviewDesk.aiModel}>· {modelName(wb.reviewDesk.aiModel)}</span>{/if}</div>
          {#if wb.reviewDesk?.id === job.id}{#key job.id}<ReviewProposals {wb} {job} />{/key}{/if}
        {:else}
          {#if !shownPack && job.state !== 'completed'}<div class="attachment-only">{@render attachment({ path: job.modpack, name: instance?.name ?? pack })}</div>{/if}
        <div class="byline"><AnvilMark class="h-3.5 w-4 text-cream" /><span>moru</span>{#if job.model}<span title={job.model}>· {modelName(job.model, facts.find(job.model))}</span>{/if}{#if job.reasoning_effort}<span>· {settingsCopy[wb.locale].effort} {settingsCopy[wb.locale][job.reasoning_effort]}</span>{/if}<span>· {wb.time(run?.started ?? job.created_ms)}</span></div>
        {#if job.state === 'completed'}<details class="prior-steps"><summary>{wb.text.preparing} · {wb.text.plan}</summary>{@render steps()}</details>{:else}{@render steps()}{/if}
        {#if run?.error}<Notice text={wb.text} notice={{ title: 'error', cause: mapCause(run.error, wb.locale) ?? undefined, detail: run.error }} />{/if}
        {#if scan && job.state !== 'completed'}{@const shown = estimate(scan, job.slow)}<div class="model-strip"><small>{wb.text.translateModel}</small><b title={job.model}>{modelName(job.model, facts.find(job.model))}</b>{#if unpricedApi(scan, job.slow)}<span>{wb.text.unpricedApi}</span>{:else if local}<span>{wb.text.localCost}</span>{:else if shown}<span>{wb.text.estimate} {wb.money(shown.low)}</span>{/if}</div>{/if}
        <div class="run-card">
          {#if job.state === 'running' || wb.liveId === job.id}<svg class="progress-ring" viewBox="0 0 28 28" aria-hidden="true"><circle cx="14" cy="14" r="11" />{#if progressTotal && progressDone != null}<circle class="ring-value" cx="14" cy="14" r="11" pathLength="100" stroke-dasharray={Math.min(100,100*progressDone/progressTotal)+' 100'} />{/if}</svg>{:else if job.state === 'completed'}<Check class="ok-text" size={18}/>{:else}<Pause size={16}/>{/if}
          <div class="min-w-0 flex-1"><b>{run?.signal === 'cancel' ? words.stopping : run?.signal === 'pause' ? words.pausing : preparing ? words[preparing.phase] : wb.text[wb.jobStatus(job)]}{#if progressTotal != null && progressDone != null}{` · ${wb.number(progressDone)} / ${wb.number(progressTotal)}`}{/if}</b>
            <p class="factline">
              {#if elapsed}<span>{wb.text.elapsed} {elapsed}</span>{/if}
              {#if figures?.left != null}<span>{lanes.remaining.replace('{time}', wb.elapsed(roughSeconds(figures.left)))}</span>{/if}
              {#if failed}<span>{wb.text.failed} {wb.number(failed)}</span>{/if}
              {#if !elapsed}<span>{wb.date(job.updated_ms)}</span>{/if}
            </p></div>
          {#if wb.liveId === job.id && run?.canInterrupt}<button class="control" type="button" disabled={Boolean(run.signal)} onclick={() => wb.signal(job!.id,'pause')}><Pause size={13}/>{wb.text.pause}</button>{/if}
        </div>
        {#if pause && job.state === 'paused' && pause.reason !== 'user'}
          {@const refusal = accountCause(wb.text, pause.detail)}
          <p class="factline"><strong>{wb.text[pause.reason]}</strong>{#if refusal}<span>{refusal}</span>{/if}{#if pause.resume_at_ms}<span>{wb.text.availableAt} · {@render reopen(pause.resume_at_ms)}</span>{/if}{#if rowsLeft > 0}<span>{lanes.leftRows.replace('{n}', wb.number(rowsLeft))}</span>{/if}</p>
        {/if}
        {#if job.state === 'completed'}<CompletionShare {wb} {job} />{/if}
        {#if proposals}<p class="factline" role="status">{proposals}</p>{/if}
        {#if run?.workers.rows.length}<details class="completed-workers"><summary>{wb.text.workerRecord} · {words.retained} {wb.number(run.workers.rows.length)}</summary><WorkerActivity {wb} /></details>{/if}
        {#if result && totals}
          <div class="result-band stack">
            <dl class="result-figures">
              {#each [[wb.text.passed,wb.number(totals.translated)], [words.memoryHits,wb.number(totals.tm_hits)], [words.translationTime,wb.elapsed(Math.round(result.stats.duration_seconds))], local ? [lanes.cost,wb.text.localCost] : [wb.text.apiCost,job.api_price_known ? wb.money(job.usage.cost) : '—'], [wb.text.failed,wb.number(totals.failed)]] as [label,value] (label)}<div><dt>{label}</dt><dd>{value}</dd></div>{/each}
            </dl>
            {#if totals.previous}<p class="factline">{wb.text.previousReuse.replace('{n}', wb.number(totals.previous))}</p>{/if}
            {#if totals.pending}<p class="factline">{wb.text.pending} {wb.number(totals.pending)}</p>{/if}
            <FailedRetry {wb} {job} stats={result.stats} />
            {#if result.unsupported_files.length}
              <details class="detail-text">
                <summary class="warning-text">{wb.text.unsupported} · {wb.number(result.unsupported_files.length)}</summary>
                <ul class="mono mt-1 list-disc pl-4">{#each result.unsupported_files as path (path)}<li>{path}</li>{/each}</ul>
              </details>
            {/if}
            {#if result.hardcoded?.length}<HardcodedMods {wb} mods={result.hardcoded} />{/if}
          </div>
        {/if}
        {#if result?.report_warning}
          <details class="record-card detail-text">
            <summary class="warning-text">{wb.text.reportErrors} · {wb.text.warning}</summary>
            <pre class="raw-error mono mt-1">{result.report_warning}</pre>
          </details>
        {/if}
        {#if wb.reviewDesk}
          <div class="actions">
            <button type="button" class="control" onclick={() => wb.doCommand('review')}>{wb.text.reviewOpen}</button>
            {#if job.state === 'completed'}
              <button type="button" class="control" onclick={() => wb.open('export')}>{wb.text.exportOpen}</button>
            {/if}
          </div>
        {/if}
        {/if}
      {/if}
      {#if draftAction || jobAction}
        <div class="action-dock">
          {#if job?.is_mock && job.state === 'paused'}
            <div><button type="button" class="control" onclick={() => wb.open('toolbox')}>{wb.text.toolbox}</button></div>
          {:else if job}
            <StartControls {wb} {job} />
          {:else if existing}
            <ExistingCard {wb} found={existing} />
          {:else}
            <StartControls {wb} />
          {/if}
        </div>
      {/if}
    </div>
  </div>

  <div class="composer-wrap">
    {#if menu.length}
      <div class="slash-menu" role="group" aria-label={wb.text.commandMenu}>
        <h2 class="menu-title">{wb.text.commandMenu}</h2>
        {#each menu as id, index (id)}
          {@const [, ko, label] = byId.get(id)!}
          {@const name = wb.locale === 'ko' ? ko : id}
          {@const detail = id === 'account' ? [wb.text.discord, wb.account?.name].filter(Boolean).join(' · ') : commandDetail(name, wb.text[label])}
          <button class={['side-action command', { highlight: index === commandIndex }]} type="button" onclick={() => selectCommand(id)}>
            <span class="mono command-name">/{name}</span>
            <span class="command-detail truncate subtle">{detail ?? ''}</span>
            {#if id === 'review' && wb.reviewIssues}<span class="command-count">{wb.number(wb.reviewIssues)}</span>{/if}
            {#if shortcuts[id]}<kbd>Ctrl+{shortcuts[id]}</kbd>{/if}
          </button>
        {/each}
      </div>
    {/if}
    <div class="composer">
      <textarea rows="1" class="composer-input" aria-label={wb.text.message} placeholder={wb.text.message}
        bind:this={composer} bind:value={message} onkeydown={keydown}
        oninput={() => { commandIndex = -1; menuClosed = false; }}
        oncompositionstart={() => (composing = true)}
        oncompositionend={() => { composing = false; compositionEnded = performance.now(); }}></textarea>
      <button type="button" class="icon-control quiet" aria-label={wb.text.attach} title={wb.text.attach}
        disabled={wb.attaching || wb.scanning} onclick={() => wb.choosePack()}><Paperclip size={17} strokeWidth={1.5} /></button>
      <button type="button" class={['control send', { primary: Boolean(message.trim()) }]} aria-label={wb.text.send} title={wb.text.send}
        disabled={!message.trim() || (blocked && !message.startsWith('/'))} onclick={send}><ArrowUp size={17} strokeWidth={1.5} /></button>
    </div>
    <div class="context-row">
      <span class="context-folder" title={job?.modpack ?? wb.folder ?? wb.text.noFolder}>
        <Folder size={13} strokeWidth={1.5} class="shrink-0" />
        <span class="truncate">{job ? jobName(job) : wb.folder ? wb.folderName : wb.text.noFolder}</span>
      </span>
      <button type="button" title={`${wb.text.chatModel} · ${chatModel || wb.text.direct}`} onclick={() => wb.open('models')}>
        <MessageSquare size={13} strokeWidth={1.5} /><span class="truncate"><span class="prefix">{`${wb.text.chatModel} · `}</span>{chatModel ? modelName(chatModel, facts.find(chatModel)) : wb.text.direct}</span>
      </button>
      <button type="button" title={`${wb.text.translateModel} · ${translateModel || wb.text.noModel}`} onclick={() => wb.open('models')}>
        <Cpu size={13} strokeWidth={1.5} /><span class="truncate"><span class="prefix">{`${wb.text.translateModel} · `}</span>{translateModel ? modelName(translateModel, facts.find(translateModel)) : wb.text.noModel}</span>
      </button>
      <button type="button" title={wb.account?.name ?? wb.text.anonymous} onclick={() => wb.open('account')}>
        <User size={13} strokeWidth={1.5} /><span class="truncate">{wb.account?.name ?? wb.text.anonymous}</span>
      </button>
    </div>
  </div>
</main>

<style>
  .pack-header { display: flex; flex: none; align-items: center; gap: 12px; min-height: 60px; padding: 8px 20px; border-bottom: 1px solid var(--line-soft); }
  .pack-header h1 { margin: 0 0 2px; font-size: var(--text-md); }
  .conversation-track { display: flex; flex-direction: column; justify-content: flex-end; min-height: 100%; width: min(100%, 810px); margin: 0 auto; padding: 16px 24px; gap: 12px; }
  /* Sticky within the whole track, so the current action stays in view while the history scrolls. */
  .action-dock { position: sticky; bottom: 0; z-index: 2; padding-block: 8px; background: var(--bg); }
  .review-meta { color:var(--fg-muted); font-size:var(--text-xs); }
  .reviewing .conversation-track { height:100%; justify-content:flex-start; gap:10px; }
  .reviewing .conversation-track > :first-child { margin-top:auto; }
  .reviewing .conversation-track > :not(:global([data-review-proposals])) { flex:none; }
  .review-byline { flex-wrap:nowrap; }
  .review-history { background:var(--bg-deep); }
  .history-body { display:grid; padding:8px; gap:8px; max-height:30vh; overflow:auto; }

  .empty-mark { display: flex; align-items: center; }
  .prompt-example { display: inline-flex; align-items: center; gap: 8px; padding-block: 4px; text-align: start; color: var(--fg-2); }
  .prompt-example:hover { color: var(--cream-strong); }
  .completed-workers > summary { cursor: pointer; padding-block: 8px; font-size: var(--text-xs); color: var(--fg-muted); }
  .result-figures { display:grid; grid-template-columns:repeat(auto-fit,minmax(74px,1fr)); border:1px solid var(--line); border-radius:var(--radius-card); overflow:hidden; }
  .result-figures div { padding:8px; background:var(--surface); }
  .result-figures div + div { border-left:1px solid var(--line-soft); }
  .result-figures dt,.model-strip small { color:var(--fg-muted); font-size:var(--text-xs); }
  .result-figures dd { font-size:var(--text-md); font-variant-numeric:tabular-nums; }
  .model-strip { display:flex; flex-wrap:wrap; align-items:center; gap:8px; border:1px solid var(--line); background:var(--surface); border-radius:var(--radius-card); padding:9px 12px; font-size:var(--text-xs); }
  .model-strip b { overflow-wrap:anywhere; }
  .conversation { container-type:inline-size; }
  @container (max-width:640px) {
    .context-row .prefix { display:none; }
  }
  @container (max-width:390px) {
    .conversation-track,.pack-header,.composer-wrap { padding-inline:14px !important; }
    .context-row > .context-folder { display:none; }
  }
  .message { display: grid; justify-items: start; gap: 4px; min-width: 0; }
  .message header { display: flex; align-items: center; gap: 6px; color: var(--fg-muted); font-size: var(--text-xs); }
  .message time { font-size: var(--text-2xs); font-variant-numeric: tabular-nums; }
  .message .bubble { min-width: 0; max-width: 94%; }
  .message p { color: var(--fg); font-size: var(--text-base); line-height: var(--leading-body); white-space: pre-wrap; overflow-wrap: anywhere; }
  .message.user-message { justify-items: end; }
  .message.user-message .bubble, .attachment-only { padding: 9px 12px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  .attachment-only { align-self: flex-end; max-width: 94%; }
  .attached-card { display:flex; align-items:center; gap:10px; min-width:0; max-width:100%; padding:9px; border:1px solid var(--line); border-radius:var(--radius-control); background:var(--bg-deep); }
  .bubble .attached-card { margin-top:8px; }
  .attached-card > span { min-width:0; } .attached-card b { display:block; overflow:hidden; text-overflow:ellipsis; white-space:nowrap; }
  .attached-card small { color:var(--fg-muted); font-family:var(--font-mono); max-width:32ch; }
  .header-icon { width:36px; height:36px; border-radius:var(--radius-control); object-fit:cover; }
  .byline, .rename-row, .run-card { display:flex; align-items:center; gap:8px; }
  .byline { color:var(--fg-2); flex-wrap:wrap; }
  .timeline,.run-card,.prior-steps { border:1px solid var(--line); border-radius:var(--radius-card); }
  .phase-history { border-top:1px solid var(--line-soft); } .phase-history summary { padding:6px 12px; cursor:pointer; color:var(--fg-muted); font-size:var(--text-xs); }
  .timeline > div,.phase-row { display:flex; align-items:center; gap:9px; min-height:34px; padding:5px 12px; font-size:var(--text-xs); }
  .timeline > div + div { border-top:1px solid var(--line-soft); }
  .timeline :global(svg) { width:14px; height:14px; color:var(--sage); flex:none; }
  .timeline span,.timeline small { overflow:hidden; white-space:nowrap; text-overflow:ellipsis; color:var(--fg-muted); }
  .timeline small { margin-inline-start:auto; flex:none; font-variant-numeric:tabular-nums; }
  .prior-steps > summary { padding:7px 12px; color:var(--fg-muted); cursor:pointer; }
  .run-card { gap:12px; padding:10px 13px; background:var(--surface); }
  .run-card b { font-size:var(--text-sm); } .progress-ring { width:26px; height:26px; flex:none; fill:none; stroke:var(--line-strong); stroke-width:3; transform:rotate(-90deg); }
  .ring-value { stroke:var(--sage); }
  .rename-row { padding:8px 12px; }
  .job-menu { position:relative; flex:none; }
  .job-menu summary { list-style:none; cursor:pointer; } .job-menu summary::-webkit-details-marker { display:none; }
  .job-menu[open] summary { background:var(--surface-2); }
  .job-options { position:absolute; z-index:5; inset:calc(100% + 5px) 0 auto auto; min-width:210px; padding:5px; background:var(--surface-2); border:1px solid var(--line-strong); box-shadow:var(--shadow-pop); border-radius:var(--radius-pop); }
  .job-options button { display:flex; align-items:center; gap:10px; width:100%; min-height:33px; padding:5px 10px; text-align:start; }
  .job-options button:hover:not(:disabled) { background:var(--surface); }
  .job-options button:disabled { opacity:0.65; }
  .composer-wrap { position: relative; padding: 10px 22px 6px; border-top: 1px solid var(--line-soft); background: var(--bg); }
  .composer { display: flex; align-items: flex-end; gap: 4px; min-width: 0; padding: 5px 6px 5px 16px; border: 1px solid var(--line); border-radius: 22px; background: var(--surface); }
  .composer:focus-within { border-color: var(--line-strong); }
  .composer-input { flex: 1; min-width: 0; min-height: 32px; max-height: 126px; padding: 4px 2px; resize: none; border: 0; background: transparent; color: var(--fg); font-size: var(--text-base); line-height: var(--leading-body); }
  .composer-input::placeholder { color: var(--fg-subtle); }
  .send { width: 32px; padding: 0; border-radius: var(--radius-full); }
  /* One line at every width, so the composer never pushes the start row out of view. */
  .context-row { display: flex; align-items: center; gap: 8px; min-width: 0; margin-top: 5px; color: var(--fg-muted); font-size: var(--text-xs); }
  .context-row > * { display: flex; align-items: center; gap: 4px; flex: 0 1 auto; min-width: 0; }
  .context-row button { padding: 2px; }
  .context-row > button:last-child { margin-inline-start:auto; flex:none; max-width:30%; }
  .context-row button:hover { color: var(--fg); }
  .context-row :global(svg) { flex: none; }
  .slash-menu { position: absolute; inset: auto auto calc(100% - 4px) 20px; z-index: 2; width: min(400px, calc(100% - 40px)); max-height: 40vh; overflow: auto; padding: 4px; border: 1px solid var(--line-strong); border-radius: var(--radius-pop); background: var(--bg-deep); box-shadow: var(--shadow-pop); }
  .menu-title { padding: 6px 8px; color: var(--fg-subtle); font-size: var(--text-xs); }
  .command { min-height: 40px; }
  .slash-menu button.highlight { background: var(--surface-2); }
  .command-name { flex: none; min-width: 88px; }
  .command-detail { flex: 1; min-width: 0; }
  .command-count { flex: none; color: var(--warn); font-variant-numeric: tabular-nums; }
  kbd { flex: none; padding-inline: 4px; border: 1px solid var(--line); border-radius: var(--radius-control); color: var(--fg-subtle); font: var(--text-2xs)/var(--leading-body) var(--font-en); }
  @media (max-width: 1050px) {
    .pack-header, .conversation-track, .composer-wrap { padding-inline: 12px; }
    .slash-menu { inset-inline-start: 12px; width: min(400px, calc(100% - 24px)); }
  }
  @media (max-height: 640px) {
    .pack-header { min-height: 52px; padding-block: 6px; }
    .composer-wrap { padding-block: 8px 4px; }
    .context-row { margin-top: 3px; }
  }
</style>
