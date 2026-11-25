<script lang="ts">
  import { ArrowUp, Check, Cpu, Folder, Package, Paperclip, Pause, Play, User } from '@lucide/svelte';
  import { tick, untrack } from 'svelte';
  import AnvilMark from './AnvilMark.svelte';
  import Draft from './Draft.svelte';
  import Notice from './Notice.svelte';
  import { basename } from './ipc';
  import { actions, jobName, languagePair, toolLabel, type Command, type WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  let message = $state('');
  let commandIndex = $state(-1);
  let menuClosed = $state(false);
  let composer: HTMLTextAreaElement;
  let scroll: HTMLDivElement;
  let composing = false;
  let compositionEnded = -Infinity;
  let menu = $derived(!menuClosed && message.startsWith('/') && !/\s/.test(message)
    ? actions.filter(([id, ko]) => `/${id}`.startsWith(message) || `/${ko}`.startsWith(message)) : []);
  let job = $derived(wb.job);
  let run = $derived(wb.run);
  let result = $derived(run?.result);
  let pause = $derived(run?.pause ?? job?.pause);

  $effect(() => {
    const thread = wb.thread;
    const last = thread.entries.at(-1);
    if (!last) return;
    if (last.kind !== 'action') last.text;
    untrack(() => {
      const nearEnd = scroll && scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 100;
      if (nearEnd || last.kind === 'user') void tick().then(() => { if (scroll) scroll.scrollTop = scroll.scrollHeight; });
    });
  });

  function send() {
    if (!message.trim() || (wb.thread.inFlight && !message.startsWith('/'))) return;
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
      const selected = menu[commandIndex];
      if (selected) selectCommand(selected[0]);
      else send();
    }
  }
</script>

<main class="conversation flex min-h-0 min-w-0 flex-col" aria-label={wb.text.chat}>
  <header class="pack-header">
    <div class="pack-icon"><Package size={20} strokeWidth={1.5} /></div>
    <div class="min-w-0 flex-1">
      <h1 class="truncate name-original" title={job?.modpack ?? wb.folder ?? undefined}>
        {job ? jobName(job) : wb.folder ? basename(wb.folder) : wb.text.newJob}
      </h1>
      <p class="factline truncate">
        {#if job}
          <span>{languagePair(job)}</span><span>{wb.text[wb.jobStatus(job)]}</span>
          {#if job.is_example}<span class="badge">{wb.text.example}</span>{/if}
          {#if job.is_mock}<span class="badge">{wb.text.mockJob}</span>{/if}
        {:else if wb.folder}
          <span>{languagePair(wb.pair)}</span>{#if wb.example}<span class="badge">{wb.text.example}</span>{/if}
        {:else}
          <span>{wb.text.noFolder}</span>
        {/if}
      </p>
    </div>
    <button class="icon-control quiet" type="button" aria-label={wb.text.chooseFolder} title={wb.text.chooseFolder}
      disabled={wb.attaching || wb.scanning} onclick={() => wb.attach()}><Folder size={17} strokeWidth={1.5} /></button>
  </header>

  <div class="pane-scroll flex-1" bind:this={scroll}>
    <div class="conversation-track stack">
      {#if wb.notice}<Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />{/if}
      {#if wb.thread.entries.length}
        <section class="stack" role="log" aria-label={wb.text.messages}>
          {#each wb.thread.entries as entry (entry.id)}
            {#if entry.kind === 'action'}
              <div class="actions">
                <button class="control" type="button" onclick={() => wb.tool(entry.action)}>
                  <Check size={14} strokeWidth={1.5} class="ok-text" />{wb.text.tool} · {wb.text[toolLabel[entry.action]]}
                </button>
              </div>
            {:else}
              <article class:user-message={entry.kind === 'user'} class="message">
                <header>
                  {#if entry.kind === 'assistant'}<AnvilMark class="h-3.5 w-4 text-cream" />moru{:else}{wb.text.me}{/if}
                </header>
                <p>{entry.text}</p>
              </article>
            {/if}
          {/each}
          {#if wb.thread.inFlight}<p class="factline" role="status">{wb.text.chatWaiting}</p>{/if}
        </section>
      {/if}
      {#if !job}
        {#if !wb.folder && !wb.thread.entries.length}
          <div class="empty-mark">
            <AnvilMark class="h-8 w-10 text-cream" />
            <p>{wb.text.workbench}</p>
            <button type="button" class="control quiet" onclick={async () => { message = wb.text.examplePrompt; await tick(); composer.focus(); }}>“{wb.text.examplePrompt}”</button>
          </div>
        {/if}
        <Draft {wb} />
        {#if wb.live && !wb.liveId}<p class="factline" role="status">{wb.text.starting}</p>{/if}
      {:else}
        {#if run?.error}<Notice text={wb.text} notice={{ title: 'error', detail: run.error }} />{/if}
        <div class="record-card stack">
          <div class="actions justify-between">
            <div class="stack gap-1">
              <strong>{wb.text[wb.jobStatus(job)]}</strong>
              {#if run?.total}<span class="factline">{wb.text.settled} <strong>{wb.number(run.done)} / {wb.number(run.total)}</strong></span>{/if}
            </div>
            {#if wb.liveId === job.id && run}
              <div class="actions">
                <button type="button" class="control" disabled={Boolean(run.signal)} onclick={() => wb.signal(job.id, 'pause')}>
                  <Pause size={14} strokeWidth={1.5} />{run.signal ? wb.text.pausing : wb.text.pause}
                </button>
                {#if !run.signal}
                  <button type="button" class="control quiet" onclick={() => wb.open('cancel', job.id)}>{wb.text.cancelJob}</button>
                {/if}
              </div>
            {:else if job.is_mock && job.state === 'paused'}
              <button type="button" class="control" onclick={() => wb.open('toolbox')}>{wb.text.toolbox}</button>
            {:else if wb.canResume(job)}
              <button type="button" class="control primary" onclick={() => wb.open('resume', job.id)}>
                <Play size={14} strokeWidth={1.5} />{wb.text.resume}
              </button>
            {/if}
          </div>
          {#if run?.total}<progress class="run-meter" max={run.total} value={run.done} aria-label={wb.text.progress}></progress>{/if}
          {#if pause && pause.reason !== 'user'}
            <div class="stack gap-1">
              <p class="warning-text">{wb.text[pause.reason]}</p>
              {#if job.model.startsWith('chatgpt/') && pause.reason === 'quota'}
                <button type="button" class="control primary" onclick={() => wb.manageChatGptUsage()}>{wb.text.chatGptManage}</button>
              {/if}
              {#if pause.resume_at_ms}<p class="factline">{wb.text.availableAt} <time>{wb.date(pause.resume_at_ms)}</time></p>{/if}
              {#if pause.detail}
                <details class="detail-text"><summary>{wb.text.raw}</summary><pre class="raw-error mono">{pause.detail}</pre></details>
              {/if}
            </div>
          {/if}
          {#if result}
            <p class="factline">
              <span>{wb.text.files} <strong>{wb.number(result.stats.total_files)}</strong></span>
              <span>{wb.text.passed} <strong>{wb.number(result.stats.translated_entries)}</strong></span>
              <span>{wb.text.tm_hit} <strong>{wb.number(result.stats.tm_hits)}</strong></span>
              <span>{wb.text.failed} <strong>{wb.number(result.stats.failed_entries)}</strong></span>
              {#if result.stats.pending_entries}<span>{wb.text.pending} <strong>{wb.number(result.stats.pending_entries)}</strong></span>{/if}
            </p>
            {#if result.unsupported_files.length}
              <details class="detail-text">
                <summary class="warning-text">{wb.text.unsupported} · {wb.number(result.unsupported_files.length)}</summary>
                <ul class="mono mt-1 list-disc pl-4">{#each result.unsupported_files as path (path)}<li>{path}</li>{/each}</ul>
              </details>
            {/if}
          {/if}
        </div>
        {#if result?.publication_error}
          <Notice text={wb.text} notice={{ title: 'error', detail: result.publication_error }} />
        {/if}
        {#if result?.report_warning}
          <details class="record-card detail-text">
            <summary class="warning-text">{wb.text.reportErrors} · {wb.text.warning}</summary>
            <pre class="raw-error mono mt-1">{result.report_warning}</pre>
          </details>
        {/if}
        {#if job.state !== 'running'}
          <div class="actions">
            <button type="button" class="control primary" onclick={() => wb.doCommand('review')}>{wb.text.reviewOpen}</button>
            {#if job.state === 'completed'}
              <button type="button" class="control" onclick={() => wb.open('export')}>{wb.text.exportOpen}</button>
              {#if job.publication}<button type="button" class="control" onclick={() => wb.open('publish')}>{wb.text.published}</button>{/if}
            {/if}
          </div>
        {/if}
      {/if}
    </div>
  </div>

  <div class="composer-wrap">
    {#if menu.length}
      <div class="slash-menu" role="group" aria-label={wb.text.commandMenu}>
        <h2 class="p-2 text-xs subtle">{wb.text.commandMenu}</h2>
        {#each menu as [id, ko, label], index (id)}
          <button class="side-action" class:highlight={index === commandIndex} type="button" onclick={() => selectCommand(id)}>
            <span class="mono command-name">/{wb.locale === 'ko' ? ko : id}</span><span class="truncate subtle">{wb.text[label]}</span>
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
        disabled={wb.attaching || wb.scanning} onclick={() => wb.attach()}><Paperclip size={17} strokeWidth={1.5} /></button>
      <button type="button" class:primary={Boolean(message.trim())} class="control send" aria-label={wb.text.send} title={wb.text.send}
        disabled={!message.trim() || (wb.thread.inFlight && !message.startsWith('/'))} onclick={send}><ArrowUp size={17} strokeWidth={1.5} /></button>
    </div>
    <div class="context-row">
      <span class="flex min-w-0 items-center gap-1" title={job?.modpack ?? wb.folder ?? wb.text.noFolder}>
        <Folder size={13} strokeWidth={1.5} class="shrink-0" />
        <span class="truncate">{job ? jobName(job) : wb.folder ? basename(wb.folder) : wb.text.noFolder}</span>
      </span>
      <button type="button" title={wb.settings?.lead_model || wb.text.direct} onclick={() => wb.open('models')}>
        <Cpu size={13} strokeWidth={1.5} /><span class="truncate">{wb.text.chatModel} · {wb.settings?.lead_model || wb.text.direct}</span>
      </button>
      <button type="button" title={job?.model || wb.settings?.translate_model || wb.text.noModel} onclick={() => wb.open('models')}>
        <Cpu size={13} strokeWidth={1.5} /><span class="truncate">{wb.text.translateModel} · {job?.model || wb.settings?.translate_model || wb.text.noModel}</span>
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
  .pack-icon { display: grid; flex: none; width: 36px; height: 36px; place-items: center; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--bg-deep); color: var(--cream); }
  .conversation-track { max-width: 810px; margin: 0 auto; padding: 24px; }
  .empty-mark { display: grid; justify-items: start; gap: 4px; padding: 24px 0 16px; color: var(--fg); font-size: var(--text-lg); font-weight: 650; }
  .empty-mark button { font-size: var(--text-sm); }
  .message { display: grid; justify-items: start; gap: 4px; min-width: 0; }
  .message header { display: flex; align-items: center; gap: 4px; color: var(--fg-muted); font-size: var(--text-xs); }
  .message p { max-width: 94%; padding: 8px 12px; border: 1px solid var(--line-soft); border-radius: var(--radius-card); color: var(--fg); font-size: var(--text-base); line-height: var(--leading-body); white-space: pre-wrap; overflow-wrap: anywhere; }
  .message.user-message { justify-items: end; }
  .message.user-message p { border-color: var(--line); background: var(--surface); }
  .composer-wrap { position: relative; padding: 12px 20px 6px; border-top: 1px solid var(--line-soft); background: var(--bg); }
  .composer { display: flex; align-items: flex-end; gap: 4px; min-width: 0; padding: 5px 6px 5px 12px; border: 1px solid var(--line); border-radius: var(--radius-card); background: var(--surface); }
  .composer-input { flex: 1; min-width: 0; min-height: 32px; max-height: 126px; padding: 4px 2px; resize: vertical; border: 0; background: transparent; color: var(--fg); font-size: var(--text-base); line-height: var(--leading-body); }
  .composer-input::placeholder { color: var(--fg-subtle); }
  .send { width: 34px; padding: 0; }
  .context-row { display: flex; align-items: center; gap: 8px; min-width: 0; margin-top: 5px; color: var(--fg-muted); font-size: var(--text-xs); }
  .context-row button { display: flex; align-items: center; gap: 4px; flex: 0 1 auto; min-width: 0; padding: 2px; }
  .context-row button:hover { color: var(--fg); }
  .context-row button :global(svg) { flex: none; }
  .slash-menu { position: absolute; inset: auto 20px calc(100% - 4px); z-index: 2; max-height: 40vh; overflow: auto; padding: 4px; border: 1px solid var(--line-strong); border-radius: var(--radius-pop); background: var(--bg-deep); box-shadow: var(--shadow-pop); }
  .slash-menu button.highlight { background: var(--surface-2); }
  .command-name { min-width: 88px; }
  @media (max-width: 1050px) {
    .pack-header, .conversation-track, .composer-wrap { padding-inline: 12px; }
    .slash-menu { inset-inline: 12px; }
    .context-row { flex-wrap: wrap; gap: 2px 8px; }
  }
</style>
