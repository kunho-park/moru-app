<script lang="ts">
  import { ShieldCheck, Trash2, X } from '@lucide/svelte';
  import { copy as baseCopy } from './copy';
  import type { JobCard } from './flow';
  import { flowCopy } from './flowCopy';
  import type { Locale } from './ipc';
  import { modal } from './modal';
  import PackAvatar from './PackAvatar.svelte';

  let {
    job,
    locale,
    busy = false,
    onConfirm,
    onCancel,
  }: {
    job: JobCard;
    locale: Locale;
    busy?: boolean;
    onConfirm: () => void;
    onCancel: () => void;
  } = $props();

  let t = $derived(flowCopy(locale));
  let base = $derived(baseCopy(locale));
  const headingId = $props.id();

  const question = modal(() => { if (!busy) onCancel(); });
</script>

<!-- svelte-ignore a11y_autofocus -->
<dialog class="modal-scrim" role="alertdialog" aria-labelledby={headingId} {@attach question}
  onpointerdown={(event) => { if (event.target === event.currentTarget && !busy) onCancel(); }}>
  <div class="modal-card">
    <header class="drawer-head">
      <h2 id={headingId} class="drawer-title">{t.deleteModalTitle}</h2>
      <button type="button" class="icon-control quiet" aria-label={base.close} disabled={busy} onclick={onCancel}>
        <X size={18} />
      </button>
    </header>

    <div class="modal-body">
      <div class="pack-row-preview">
        <PackAvatar name={job.pack.name} icon={job.pack.icon} map={job.pack.map} size="sm" />
        <strong class="name-original truncate" title={job.pack.name}>{job.pack.name}</strong>
      </div>

      <div class="notice-box is-ok">
        <ShieldCheck size={19} class="ok-text" aria-hidden="true" />
        <div class="notice-box-body">
          <span class="notice-box-sub">{t.deleteModalKeep}</span>
        </div>
      </div>

      <p class="fact-line">{t.deleteModalDrop}</p>
    </div>

    <footer class="modal-foot">
      <button type="button" class="btn btn-secondary" autofocus disabled={busy} onclick={onCancel}>
        {base.cancel}
      </button>
      <button type="button" class="btn btn-danger" disabled={busy} onclick={onConfirm}>
        <Trash2 size={16} aria-hidden="true" />{t.deleteConfirmBtn}
      </button>
    </footer>
  </div>
</dialog>

<style>
  .pack-row-preview { display: flex; align-items: center; gap: 10px; padding: 10px 12px; border-radius: var(--radius-card); background: var(--surface); border: 1px solid var(--line-soft); }
  .pack-row-preview strong { font-size: var(--fs-base); color: var(--fg); min-width: 0; }
</style>
