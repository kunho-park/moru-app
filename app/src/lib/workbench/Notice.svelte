<script lang="ts">
  import { CircleAlert, X } from '@lucide/svelte';
  import type { Copy } from './copy';
  import { errorDetail } from './ipc';
  import { accountCause } from './signIn.svelte';
  import type { Notice } from './state.svelte';

  let { text, notice, dismiss }: { text: Copy; notice: Notice; dismiss?: () => void } = $props();
</script>

<div class="notice-box is-danger notice" role="alert">
  <CircleAlert class="danger-text shrink-0 mt-0.5" size={18} strokeWidth={1.7} aria-hidden="true" />
  <div class="notice-box-body">
    <strong class="notice-box-title">{notice.cause ?? accountCause(text, notice.detail) ?? text[notice.title]}</strong>
    {#if notice.detail}
      <details class="detail-text mt-1">
        <summary>{text.raw}</summary>
        <pre class="raw-error mono mt-1">{errorDetail(notice.detail)}</pre>
      </details>
    {/if}
  </div>
  {#if dismiss}
    <button type="button" class="icon-control quiet -my-1" onclick={dismiss} aria-label={text.close}><X size={15} strokeWidth={1.6} /></button>
  {/if}
</div>

<style>
  .notice { padding: 14px 16px; }
</style>
