<script lang="ts">
  import { ArrowUp, Ban, Check, CircleAlert, X } from '@lucide/svelte';
  import AnvilMark from './AnvilMark.svelte';
  import { chatCopy } from './chatCopy';
  import ChatToolCard from './ChatToolCard.svelte';
  import { actions, commandDetail, matchCommands, resolveCommand, shortcuts, type Command } from './commands';
  import { copy as baseCopy } from './copy';
  import type { ChatRun, Flow } from './flow';
  import { flowCopy, fmt, jobStatusLabel } from './flowCopy';
  import { duration } from './flowFigures';
  import { chatPriceButtonLabel } from './flowView';
  import type { Locale } from './ipc';
  import Notice from './Notice.svelte';
  import PackAvatar from './PackAvatar.svelte';
  import type { WorkbenchState } from './state.svelte';

  export type ChatSample = { user: string; reply: string; run: ChatRun };

  let {
    flow,
    wb,
    locale,
    sample = null,
    onClose,
    onStartFromChat,
  }: {
    flow: Flow;
    wb: WorkbenchState;
    locale: Locale;
    sample?: ChatSample | null;
    onClose: () => void;
    onStartFromChat?: (run: ChatRun) => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  let cText = $derived(chatCopy(locale));
  let num = $derived(new Intl.NumberFormat(locale));

  let message = $state('');
  let commandIndex = $state(-1);
  let menuClosed = $state(false);
  let composing = false;
  let compositionEnded = -Infinity;
  let sampleOver = $state(false);

  const byId = new Map(actions.map((action) => [action[0], action]));
  let menu = $derived(menuClosed ? [] : matchCommands(message, wb.commands));
  let blocked = $derived(wb.thread.inFlight && !wb.thread.asking);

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

  function onKeydown(event: KeyboardEvent) {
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
      else if (menu.length > 1 && !resolveCommand(message, wb.commands)) commandIndex = 0;
      else send();
    }
  }
</script>

<div class="drawer" role="dialog" aria-modal="true" aria-label={t.chatTitle}>
  <header class="drawer-head">
    <h2 class="drawer-title">{t.chatTitle}</h2>
    <button type="button" class="icon-control quiet" aria-label={base.close} onclick={onClose}>
      <X size={18} />
    </button>
  </header>

  <div class="drawer-body">
    {#if wb.notice}
      <Notice text={wb.text} notice={wb.notice} dismiss={() => (wb.notice = null)} />
    {/if}

    <div class="chat-log" role="log" aria-label={base.messages}>
      {#if sample && wb.thread.entries.length === 0}
        <article class="chat-msg is-user">
          <div class="chat-bubble">{sample.user}</div>
        </article>
        <article class="chat-msg">
          <div class="chat-byline"><AnvilMark class="anvil-sm" /><span>moru</span></div>
          {#if sample.reply}<div class="chat-bubble">{sample.reply}</div>{/if}
          {@render runCard(sampleOver ? { state: 'cancelled' } : sample.run, () => (sampleOver = true))}
        </article>
      {:else if wb.thread.entries.length === 0}
        <div class="empty-chat">
          <p>{t.chatEmptyHint}</p>
          <button type="button" class="btn btn-sm btn-secondary" onclick={() => { message = base.examplePrompt; }}>
            “{base.examplePrompt}”
          </button>
        </div>
      {:else}
        {#each wb.thread.entries as entry (entry.id)}
          {#if entry.kind === 'tool'}
            {@const card = entry.card}
            {@const run = card.run && flow.chatRun(card.run)}
            {#if run}{@render runCard(run, () => { card.run = null; })}{:else}<ChatToolCard {wb} {card} />{/if}
          {:else if entry.kind === 'stopped'}
            <p class="fact-line" role="status">
              <X size={13} aria-hidden="true" />
              {cText.statusCancelled} · {cText[entry.cause === 'left' ? 'stoppedLeft' : 'stoppedPack']}
            </p>
          {:else}
            <article class={['chat-msg', { 'is-user': entry.kind === 'user' }]}>
              {#if entry.kind === 'assistant'}
                <div class="chat-byline"><AnvilMark class="anvil-sm" /><span>moru</span></div>
              {/if}
              <div class="chat-bubble">{entry.text}</div>
            </article>
          {/if}
        {/each}
      {/if}
    </div>
  </div>

  <div class="composer-area">
    {#if menu.length > 0}
      <div class="slash-menu" role="group" aria-label={base.commandMenu}>
        {#each menu as id, idx (id)}
          {@const [, ko, label] = byId.get(id)!}
          {@const name = locale === 'ko' ? ko : id}
          {@const detail = commandDetail(name, base[label])}
          <button type="button" class={['slash-item', { 'is-hi': idx === commandIndex }]} onclick={() => selectCommand(id)}>
            <span class="mono">/{name}</span>
            {#if detail}<span class="truncate subtle">{detail}</span>{/if}
            {#if shortcuts[id]}<kbd class="kbd">Ctrl+{shortcuts[id]}</kbd>{/if}
          </button>
        {/each}
      </div>
    {/if}

    <form class="chat-composer" onsubmit={(event) => { event.preventDefault(); send(); }}>
      <input
        type="text"
        class="text-input"
        bind:value={message}
        placeholder={t.chatPlaceholder}
        aria-label={t.chatPlaceholder}
        onkeydown={onKeydown}
        oninput={() => { commandIndex = -1; menuClosed = false; }}
        oncompositionstart={() => (composing = true)}
        oncompositionend={() => { composing = false; compositionEnded = performance.now(); }}
      />
      <button type="submit" class={['btn btn-sm send-btn', message.trim() ? 'btn-primary' : 'btn-soft']}
        aria-label={base.send} disabled={!message.trim() || (blocked && !message.startsWith('/'))}>
        <ArrowUp size={17} aria-hidden="true" />
      </button>
    </form>
  </div>
</div>

{#snippet runCard(run: ChatRun, dismiss: () => void)}
  {#if run.state === 'running' || run.state === 'ended'}
    {@const pct = run.job.progress != null ? Math.round(run.job.progress * 100) : null}
    <div class="run-card plate">
      <div class="run-card-head">
        <PackAvatar name={run.job.pack.name} icon={run.job.pack.icon} map={run.job.pack.map} size="sm" />
        <strong class="name-original truncate" title={run.job.pack.name}>{run.job.pack.name}</strong>
        <span class={['pill', run.state === 'ended' ? 'pill-sage' : 'pill-cream']}>
          {#if run.state === 'ended'}<Check size={12} aria-hidden="true" />{/if}
          {jobStatusLabel(run.job.status, t)}
        </span>
      </div>
      {#if pct !== null}
        <div class="progress-track small"><div class="progress-fill" style:width={`${pct}%`}></div></div>
        <p class="fact-line">
          <span>{pct}%</span>
          {#if run.job.lines}
            <span class="fact-dot" aria-hidden="true"></span>
            <span>{fmt(t.linesCount, { done: num.format(run.job.lines.done), total: num.format(run.job.lines.total) })}</span>
          {/if}
        </p>
      {/if}
      <div class="action-bar">
        <button type="button" class="btn btn-sm btn-primary" onclick={() => { flow.openJob(run.job.id); onClose(); }}>
          {t.chatOpenScreen}
        </button>
        {#if run.state === 'running'}
          <button type="button" class="btn btn-sm btn-danger-ghost" onclick={() => { flow.openJob(run.job.id); void flow.cancel(); }}>
            {base.cancel}
          </button>
        {/if}
      </div>
    </div>

  {:else if run.state === 'price'}
    <div class="run-card plate">
      <div class="run-card-head">
        <PackAvatar name={run.pack.name} icon={run.pack.icon} map={run.pack.map} size="sm" />
        <strong class="name-original truncate" title={run.pack.name}>{run.pack.name}</strong>
      </div>
      <p class="fact-line">
        <span>{cText.lines.replace('{n}', num.format(run.lines))}</span>
        {#if run.minutes}
          <span class="fact-dot" aria-hidden="true"></span>
          <span>{duration(run.minutes, locale)}</span>
        {/if}
      </p>
      <div class="action-bar">
        <button type="button" class="btn btn-sm btn-primary btn-block" onclick={() => { onStartFromChat?.(run); void flow.begin(); }}>
          {chatPriceButtonLabel(run, locale, t)}
        </button>
        <button type="button" class="btn btn-sm btn-ghost" onclick={dismiss}>
          {base.cancel}
        </button>
      </div>
    </div>

  {:else if run.state === 'refused'}
    <div class="run-card notice-box is-warn">
      <Ban size={18} class="warning-text" aria-hidden="true" />
      <div class="notice-box-body">
        <strong class="notice-box-title">
          {run.why === 'running' ? t.chatRefusedRunning
            : run.why === 'one_per_message' ? t.chatRefusedOne
            : t.chatRefusedOther}
        </strong>
        {#if run.job}
          <p class="notice-box-sub name-original">{run.job.pack.name}</p>
          <div class="action-bar">
            <button type="button" class="btn btn-sm btn-secondary" onclick={() => { flow.openJob(run.job!.id); onClose(); }}>
              {t.chatOpenActive}
            </button>
          </div>
        {/if}
      </div>
    </div>

  {:else}
    <div class="run-card plate">
      <p class="fact-line"><CircleAlert size={15} aria-hidden="true" />{t.chatCancelled}</p>
    </div>
  {/if}
{/snippet}

<style>
  .chat-log { display: flex; flex-direction: column; gap: 14px; }
  .chat-msg { display: flex; flex-direction: column; gap: 6px; max-width: 94%; }
  .chat-msg.is-user { align-self: flex-end; }
  .chat-byline { display: inline-flex; align-items: center; gap: 6px; font-size: var(--fs-xs); color: var(--fg-muted); }
  .chat-byline :global(.anvil-sm) { width: 15px; height: 12px; color: var(--cream); }
  .chat-bubble {
    padding: 11px 14px;
    border-radius: var(--radius-row);
    background: var(--surface);
    border: 1px solid var(--line-soft);
    font-size: var(--fs-base);
    color: var(--fg);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
  }
  .chat-msg.is-user .chat-bubble {
    background: var(--cream-soft);
    border-color: color-mix(in srgb, var(--cream) 28%, var(--line));
  }
  .empty-chat { display: flex; flex-direction: column; align-items: flex-start; gap: 12px; padding: 12px 4px; color: var(--fg-muted); font-size: var(--fs-sm); }
  .empty-chat p { margin: 0; }

  .run-card { padding: 14px; display: flex; flex-direction: column; gap: 10px; }
  .run-card-head { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .run-card-head strong { font-size: var(--fs-sm); flex: 1; min-width: 0; }
  .progress-track.small { height: 6px; }

  .composer-area { position: relative; border-top: 1px solid var(--line-soft); background: var(--bg-deep); }
  .chat-composer { display: flex; align-items: center; gap: 8px; padding: 12px 16px; }
  .chat-composer .text-input { border-radius: var(--radius-full); padding: 8px 16px; min-height: 42px; }
  .send-btn { width: 42px; min-width: 42px; padding: 0; border-radius: var(--radius-full); }

  .slash-menu {
    position: absolute;
    inset: auto 12px calc(100% + 6px) 12px;
    max-height: 240px;
    overflow-y: auto;
    padding: 4px;
    border-radius: var(--radius-pop);
    background: var(--surface);
    border: 1px solid var(--line);
    box-shadow: var(--shadow-pop);
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .slash-item { display: flex; align-items: center; gap: 8px; min-height: 40px; padding: 4px 10px; border-radius: var(--radius-control); font-size: var(--fs-xs); }
  .slash-item:hover, .slash-item.is-hi { background: var(--surface-2); }
  .slash-item .kbd { margin-inline-start: auto; }
</style>
