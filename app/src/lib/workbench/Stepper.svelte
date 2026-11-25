<script lang="ts">
  import { Minus, Plus } from '@lucide/svelte';

  // The field takes typing and the arrow keys; the buttons are for the pointer,
  // so they stay out of the tab order.
  let { value, min, max, step = 1, label, less, more, disabled = false, onchange }: {
    value: number; min: number; max: number; step?: number; label: string; less: string; more: string;
    disabled?: boolean; onchange: (value: number) => void;
  } = $props();

  function commit(next: number, field?: HTMLInputElement) {
    const kept = Math.min(max, Math.max(min, Math.round(next)));
    if (Number.isFinite(next) && kept !== value) onchange(kept);
    else if (field) field.value = String(value);
  }

  function onkeydown(event: KeyboardEvent) {
    const delta = event.key === 'ArrowUp' ? step : event.key === 'ArrowDown' ? -step : 0;
    if (!delta) return;
    event.preventDefault();
    commit(value + delta);
  }
</script>

<span class="stepper">
  <button type="button" tabindex="-1" aria-label={less} title={less} disabled={disabled || value <= min} onclick={() => commit(value - step)}>
    <Minus size={13} strokeWidth={1.5} aria-hidden="true" />
  </button>
  <input type="number" inputmode="numeric" aria-label={label} {min} {max} {step} {value} {disabled} {onkeydown}
    style:width={`${String(max).length + 2}ch`} onchange={(event) => commit(event.currentTarget.valueAsNumber, event.currentTarget)} />
  <button type="button" tabindex="-1" aria-label={more} title={more} disabled={disabled || value >= max} onclick={() => commit(value + step)}>
    <Plus size={13} strokeWidth={1.5} aria-hidden="true" />
  </button>
</span>

<style>
  .stepper { display: inline-flex; flex: none; align-items: center; height: 28px; border: 1px solid var(--line); border-radius: var(--radius-control); background: var(--bg-deep); }
  .stepper:focus-within { outline: 2px solid var(--cream); outline-offset: 2px; }
  .stepper:has(input:disabled) { opacity: 0.65; }
  button { display: grid; place-items: center; width: 26px; height: 100%; color: var(--fg-2); border-radius: var(--radius-control); }
  button:hover:not(:disabled) { background: var(--surface-2); color: var(--fg); }
  button:disabled { color: var(--fg-faint); }
  input { min-width: 0; height: 100%; padding: 0; border: 0; background: transparent; color: var(--fg); text-align: center; font: inherit; font-variant-numeric: tabular-nums; appearance: textfield; }
  input:focus { outline: none; }
  input::-webkit-inner-spin-button, input::-webkit-outer-spin-button { appearance: none; margin: 0; }
</style>
