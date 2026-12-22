<script lang="ts">
  import { CircleAlert, X } from '@lucide/svelte';
  import type { Copy } from './copy';
  import { errorDetail } from './ipc';
  import { accountCause } from './signIn.svelte';
  import type { Notice } from './state.svelte';

  let { text, notice, dismiss }: { text: Copy; notice: Notice; dismiss?: () => void } = $props();
</script>

<div class="notice record-card" role="alert">
  <CircleAlert class="mt-0.5 shrink-0" size={15} strokeWidth={1.5} />
  <div class="min-w-0 flex-1">
    {notice.cause ?? accountCause(text, notice.detail) ?? text[notice.title]}
    {#if notice.detail}
      <details class="detail-text mt-1">
        <summary>{text.raw}</summary>
        <pre class="raw-error mono mt-1">{errorDetail(notice.detail)}</pre>
      </details>
    {/if}
  </div>
  {#if dismiss}
    <button type="button" class="icon-control quiet -my-1" onclick={dismiss} aria-label={text.close}><X size={14} strokeWidth={1.5} /></button>
  {/if}
</div>

<style>
  .notice { display: flex; align-items: flex-start; gap: 8px; border-color: var(--danger-soft); color: var(--danger); }
</style>
