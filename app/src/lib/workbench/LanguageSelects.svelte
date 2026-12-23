<script lang="ts">
  import { copy as baseCopy, gameLocales } from './copy';
  import type { Flow } from './flow';
  import type { Locale } from './ipc';

  // What a pack is translated from and into, as two rows of a list.
  let { flow, source, target, locale }: { flow: Flow; source: string; target: string; locale: Locale } = $props();

  const id = $props.id();
  let base = $derived(baseCopy(locale));
  let names = $derived(new Intl.DisplayNames(locale, { type: 'language', fallback: 'none' }));
</script>

{#snippet options()}
  {#each Object.entries(gameLocales) as [code, tag] (code)}
    <option value={code}>{names.of(tag) ?? code} ({code})</option>
  {/each}
{/snippet}

<div class="kv-row">
  <label class="kv-key" for={`${id}-from`}>{base.sourceLocale}</label>
  <select id={`${id}-from`} class="select-input" value={source} onchange={(event) => flow.setLanguages(event.currentTarget.value, target)}>
    {@render options()}
  </select>
</div>
<div class="kv-row">
  <label class="kv-key" for={`${id}-into`}>{base.targetLocale}</label>
  <select id={`${id}-into`} class="select-input" value={target} onchange={(event) => flow.setLanguages(source, event.currentTarget.value)}>
    {@render options()}
  </select>
</div>
