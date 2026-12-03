/** Enlarge the existing comparison without copying images or rerunning compression.
 * Native showModal supplies focus containment, inert background and Escape handling.
 */
export function createPreviewDialog({ dialog, content, home, body, trigger, closeButton, root, fallbackFocus, onOpen = () => {} }) {
  let active = false;
  let backdropPress = false;

  const restore = () => {
    // A queued close event from a previous opening must not dismiss a new one.
    if (dialog.open || !active) return;
    active = false;
    backdropPress = false;
    home.append(content);
    root.classList.remove('preview-modal-open');
    trigger.setAttribute('aria-expanded', 'false');
    (trigger.disabled ? fallbackFocus : trigger)?.focus({ preventScroll: true });
  };
  const close = () => {
    if (dialog.open) dialog.close();
    restore();
  };
  const open = () => {
    if (active || dialog.open || trigger.disabled || content.hidden) return;
    active = true;
    body.append(content);
    try {
      dialog.showModal();
    } catch (error) {
      restore();
      throw error;
    }
    root.classList.add('preview-modal-open');
    trigger.setAttribute('aria-expanded', 'true');
    onOpen();
    closeButton.focus({ preventScroll: true });
  };
  const outside = event => {
    const rect = dialog.getBoundingClientRect();
    return event.clientX < rect.left || event.clientX > rect.right
      || event.clientY < rect.top || event.clientY > rect.bottom;
  };
  trigger.addEventListener('click', open);
  closeButton.addEventListener('click', close);
  dialog.addEventListener('close', restore);
  dialog.addEventListener('pointerdown', event => {
    backdropPress = event.target === dialog && outside(event);
  });
  dialog.addEventListener('pointercancel', () => { backdropPress = false; });
  dialog.addEventListener('click', event => {
    if (backdropPress && event.target === dialog && outside(event)) close();
    backdropPress = false;
  });
  return { open, close };
}
