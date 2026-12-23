import type { Attachment } from 'svelte/attachments';

/** Opens a dialog over the rest of the window: focus stays inside, Escape asks to close it, and whatever opened it has the
 * focus again afterwards. `onClose` is a function of its own, so that a new one from outside does not open it twice. */
export function modal(onClose: () => void): Attachment<HTMLDialogElement> {
  return dialog => {
    const opener = document.activeElement;
    const cancel = (event: Event) => {
      if (event.target !== dialog) return;
      event.preventDefault();
      onClose();
    };
    dialog.addEventListener('cancel', cancel);
    dialog.showModal();
    return () => {
      dialog.removeEventListener('cancel', cancel);
      dialog.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus();
    };
  };
}

/** When what had the focus goes away, the heading of the page has it: a keyboard and a screen reader go on from there.
 * Whoever types somewhere else is left alone. */
export const keepFocus: Attachment<HTMLElement> = shell => {
  let last: HTMLElement | null = null;
  let off = false;
  const took = (event: FocusEvent) => {
    last = event.target instanceof HTMLElement ? event.target : null;
    off = false;
  };
  const watch = new MutationObserver(() => {
    if (!last) return;
    const free = !document.activeElement || document.activeElement === document.body;
    if (last.isConnected) {
      // A button that was off while its work was done takes it back.
      if (last.matches(':disabled')) off = true;
      else if (off) {
        off = false;
        if (free) last.focus({ preventScroll: true });
      }
      return;
    }
    last = null;
    if (!free) return;
    const heading = shell.querySelector<HTMLElement>('main h1');
    if (!heading) return;
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
  });
  shell.addEventListener('focusin', took);
  watch.observe(shell, { childList: true, subtree: true, attributes: true, attributeFilter: ['disabled'] });
  return () => {
    shell.removeEventListener('focusin', took);
    watch.disconnect();
  };
};
