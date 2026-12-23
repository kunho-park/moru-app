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

/** The heading of what took the place of the part of the window that had the focus, so that a keyboard and a screen
 * reader go on from there. Whoever types somewhere else is left alone. */
export function focusHeading(root: ParentNode = document): void {
  const active = document.activeElement;
  if (active && active !== document.body && active.isConnected) return;
  const heading = root.querySelector<HTMLElement>('main h1');
  if (!heading) return;
  heading.tabIndex = -1;
  heading.focus({ preventScroll: true });
}
