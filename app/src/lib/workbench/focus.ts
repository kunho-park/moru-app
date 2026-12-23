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
  let last: Element | null = null;
  const took = (event: FocusEvent) => { last = event.target instanceof Element ? event.target : null; };
  const watch = new MutationObserver(() => {
    if (!last || last.isConnected) return;
    last = null;
    const active = document.activeElement;
    if (active && active !== document.body) return;
    const heading = shell.querySelector<HTMLElement>('main h1');
    if (!heading) return;
    heading.tabIndex = -1;
    heading.focus({ preventScroll: true });
  });
  shell.addEventListener('focusin', took);
  watch.observe(shell, { childList: true, subtree: true });
  return () => {
    shell.removeEventListener('focusin', took);
    watch.disconnect();
  };
};
