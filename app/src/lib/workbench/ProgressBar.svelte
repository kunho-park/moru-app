<script lang="ts">
  // `value`: 0 to 1, or null while nobody knows how much there is.
  let { value, label, tone = '' }: { value: number | null; label: string; tone?: string } = $props();
  let percent = $derived(value === null ? undefined : Math.round(Math.min(1, Math.max(0, value)) * 100));
</script>

<div class="progress-track" role="progressbar" aria-label={label} aria-valuemin="0" aria-valuemax="100" aria-valuenow={percent}>
  <div class={['progress-fill', tone, { 'is-endless': percent === undefined }]} style:width={percent === undefined ? undefined : `${percent}%`}></div>
</div>
