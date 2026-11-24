<script lang="ts">
  import { ArrowUp, Paperclip } from '@lucide/svelte';
</script>

<section class="flex min-h-0 min-w-0 flex-col bg-bg" aria-label="대화">
  <div class="min-h-0 flex-1 overflow-auto" role="log" aria-label="대화 기록"></div>
  <div class="border-t border-line-soft px-6 py-2.5">
    <div class="flex h-11 items-center gap-1.5 rounded-full border border-line bg-surface pr-1.5 pl-4">
      <textarea
        rows="1"
        disabled
        aria-label="메시지"
        placeholder="메시지 · /명령"
        class="h-6 min-w-0 flex-1 resize-none border-0 bg-transparent p-0 text-base leading-body text-fg outline-none placeholder:text-fg-subtle"
      ></textarea>
      <button type="button" disabled aria-label="폴더나 파일 붙이기" class="grid size-8 place-items-center rounded-full text-fg-muted">
        <Paperclip size={16} strokeWidth={1.5} />
      </button>
      <button
        type="button"
        disabled
        aria-label="보내기"
        class="grid size-8 place-items-center rounded-full border border-surface-3 bg-surface-3 text-fg-muted"
      >
        <ArrowUp size={16} strokeWidth={1.5} />
      </button>
    </div>
    <div class="mt-1.5 flex px-[7px] py-[3px] text-xs text-fg-muted">
      <span class="inline-flex items-center gap-1.5" role="status">
        <i class="size-1.5 rounded-full bg-danger" aria-hidden="true"></i>코어 연결 안 됨
      </span>
    </div>
  </div>
</section>
