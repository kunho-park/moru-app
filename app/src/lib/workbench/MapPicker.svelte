<script lang="ts">
  import { FileArchive, Folder } from '@lucide/svelte';
  import { mapText } from './mapCopy';
  import type { WorkbenchState } from './state.svelte';

  let { wb }: { wb: WorkbenchState } = $props();
  const text = $derived(mapText(wb.locale));
  const busy = $derived(wb.attaching || wb.scanning);
</script>

<div class="actions" aria-busy={busy}>
  <button type="button" class="control primary" disabled={busy} onclick={() => wb.chooseMap(false)}>
    <Folder size={16} strokeWidth={1.5} aria-hidden="true" />{text.chooseFolder}
  </button>
  <button type="button" class="control" disabled={busy} onclick={() => wb.chooseMap(true)}>
    <FileArchive size={16} strokeWidth={1.5} aria-hidden="true" />{text.chooseZip}
  </button>
</div>
