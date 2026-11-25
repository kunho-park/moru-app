<script lang="ts">
  import { ArrowRight, Check } from '@lucide/svelte';
  import { untrack } from 'svelte';
  import { locales, roles } from './copy';
  import { errorDetail, type ModelRole, type Settings } from './ipc';
  import Notice from './Notice.svelte';
  import Provider from './Provider.svelte';
  import type { WorkbenchState } from './state.svelte';

  let { wb, settings, mode, initialProvider, first = false, done }: {
    wb: WorkbenchState;
    settings: Settings;
    mode: 'models' | 'settings';
    initialProvider?: string;
    first?: boolean;
    done?: () => void;
  } = $props();
  let draft = $state(untrack(() => ({ ...settings })));
  let provider = $state(untrack(() => initialProvider ?? (settings.translate_model.split('/')[0] || 'ollama')));
  let assignRole = $state<ModelRole>('translate_model');
  let busy = $state(false);
  let saved = $state(false);
  let problem = $state<string | null>(null);
  const allRoles = Object.keys(roles) as ModelRole[];
  let visibleRoles: ModelRole[] = $derived(first ? ['lead_model', 'translate_model'] : allRoles);
  let invalid = $derived(visibleRoles.some((role) => draft[role].trim() && !/^[^/\s]+\/\S+$/.test(draft[role].trim())));

  async function save() {
    if (busy || invalid || (first && !draft.translate_model.trim())) return;
    busy = true;
    saved = false;
    problem = null;
    const next = mode === 'models' ? { ...settings } : { ...draft };
    if (mode === 'models') for (const role of visibleRoles) next[role] = draft[role].trim();
    try {
      await wb.saveSettings(next);
      saved = true;
      done?.();
    } catch (error) { problem = errorDetail(error); }
    finally { busy = false; }
  }
</script>

<div class="stack">
  {#if mode === 'models'}
    <div class="roles" role="group" aria-label={wb.text.models}>
      {#each visibleRoles as role (role)}
        <div class={['role-row', { chosen: assignRole === role }]}>
          <button class="control quiet role-label" type="button" aria-pressed={assignRole === role}
            onclick={() => (assignRole = role)} disabled={busy}>{wb.text[roles[role]]}</button>
          <input class="field mono" aria-label={wb.text[roles[role]]} placeholder={wb.text.modelId}
            type="text" spellcheck="false" autocomplete="off" bind:value={draft[role]} onfocus={() => (assignRole = role)}
            oninput={() => (saved = false)} disabled={busy} />
        </div>
      {/each}
    </div>
    {#if invalid}<p role="status" class="danger-text">{wb.text.invalidModel}</p>{/if}
    {#if first && !draft.translate_model.trim()}<p class="factline">{wb.text.translateModel} · {wb.text.noModel}</p>{/if}
    <section class="record-card stack">
      <h3 class="font-semibold">{wb.text[roles[assignRole]]} · {wb.text.modelList}</h3>
      <Provider {wb} bind:provider connection={!first} onChoose={(id) => { draft[assignRole] = id; saved = false; }} />
    </section>
  {:else}
    <div class="record-card stack">
      <label class="field-label">{wb.text.language}
        <select class="field" bind:value={draft.ui_locale} onchange={() => (saved = false)} disabled={busy}>
          {#each Object.entries(locales) as [code, label] (code)}<option value={code}>{label}</option>{/each}
        </select>
      </label>
      <label class="check-label"><input type="checkbox" bind:checked={draft.auto_upload} onchange={() => (saved = false)} disabled={busy} />{wb.text.autoUpload}</label>
      <label class="check-label"><input type="checkbox" bind:checked={draft.report_errors} onchange={() => (saved = false)} disabled={busy} />{wb.text.reportErrors}</label>
      <label class="check-label"><input type="checkbox" bind:checked={draft.report_untranslatable} onchange={() => (saved = false)} disabled={busy} />{wb.text.reportUntranslatable}</label>
    </div>
  {/if}
  {#if problem}<Notice text={wb.text} notice={{ title: 'error', detail: problem }} />{/if}
  <div class="actions justify-end">
    {#if saved}<span class="ok-text flex items-center gap-1" role="status"><Check size={14} />{wb.text.saved}</span>{/if}
    <button class="control primary" type="button" onclick={save} disabled={busy || invalid || (first && !draft.translate_model.trim())}>
      {busy ? wb.text.saving : first ? wb.text.next : wb.text.save}{#if first}<ArrowRight size={15} strokeWidth={1.5} />{/if}
    </button>
  </div>
</div>

<style>
  .roles { display: grid; gap: 5px; }
  .role-row { display: grid; gap: 8px; grid-template-columns: minmax(96px, 0.42fr) minmax(0, 1fr); }
  .role-label { justify-content: start; text-align: start; }
  .role-row.chosen .role-label { border-color: var(--line-strong); color: var(--cream); }
</style>
