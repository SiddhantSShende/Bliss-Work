/**
 * Keyboard behaviour of a `role="menu"` popup (WAI-ARIA "menu button" pattern) —
 * the half that `usePopupDismiss` (outside click, Escape, one-at-a-time) does not
 * cover. Fixes audit finding A-03 / D3: twelve popups declared `role="menu"` but
 * none of them moved focus or answered the arrow keys.
 *
 *   open            focus moves to the first enabled menu item (preventScroll —
 *                   the panel is positioned by usePopoverPosition after layout)
 *   ArrowDown/Up    next / previous item, wrapping
 *   Home / End      first / last item
 *   Escape          close; focus returns to what had it before the menu opened
 *   Tab             close; focus goes back to that element so Tab continues from
 *                   the trigger instead of from the end of <body> (the panel is
 *                   portalled) — the native Tab is NOT cancelled
 *   close (any)     focus returns to the opener when it is still on the panel or
 *                   was dropped on <body> by the panel unmounting; a menu item
 *                   that opened a dialog (which took focus) is left alone
 *
 * Items are a roving tabindex: only the active item is tabbable (tabIndex 0).
 * Items are found by role, so a menu only needs `role="menuitem"` (or
 * menuitemradio/checkbox) on its buttons.
 *
 * Pair with `usePopupDismiss`; this hook does not own open state or outside clicks.
 */
import { useEffect, useRef, type RefObject } from "react";

const ITEM_SELECTOR = [
  '[role="menuitem"]',
  '[role="menuitemradio"]',
  '[role="menuitemcheckbox"]',
]
  .map((s) => `${s}:not([disabled]):not([aria-disabled="true"])`)
  .join(",");

export function useMenuKeyboard(
  open: boolean,
  panelRef: RefObject<HTMLElement | null>,
  onClose: () => void,
): void {
  const closeRef = useRef(onClose);
  closeRef.current = onClose;

  useEffect(() => {
    if (!open) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;

    const items = () =>
      Array.from(panelRef.current?.querySelectorAll<HTMLElement>(ITEM_SELECTOR) ?? []).filter(
        (el) => !el.closest('[hidden],[aria-hidden="true"]'),
      );
    const activate = (el: HTMLElement | undefined) => {
      if (!el) return;
      for (const item of items()) item.tabIndex = item === el ? 0 : -1;
      el.focus({ preventScroll: true });
    };

    // The panel may mount a frame later than this effect (AnimatePresence, portals).
    let raf = 0;
    if (items().length) activate(items()[0]);
    else raf = requestAnimationFrame(() => activate(items()[0]));

    const onKeyDown = (e: KeyboardEvent) => {
      const panel = panelRef.current;
      const active = document.activeElement;
      if (!panel || !active || !panel.contains(active)) return;
      const list = items();
      const index = list.indexOf(active as HTMLElement);
      switch (e.key) {
        case "ArrowDown":
          e.preventDefault();
          activate(list[(index + 1) % list.length]);
          break;
        case "ArrowUp":
          e.preventDefault();
          activate(list[(index - 1 + list.length) % list.length]);
          break;
        case "Home":
          e.preventDefault();
          activate(list[0]);
          break;
        case "End":
          e.preventDefault();
          activate(list[list.length - 1]);
          break;
        case "Escape":
          e.preventDefault();
          closeRef.current();
          break;
        case "Tab":
          // Hand focus back to the trigger BEFORE the browser's own Tab runs, so
          // it moves on from the trigger rather than from the end of <body>.
          opener?.focus({ preventScroll: true });
          closeRef.current();
          break;
      }
    };
    document.addEventListener("keydown", onKeyDown);

    return () => {
      cancelAnimationFrame(raf);
      document.removeEventListener("keydown", onKeyDown);
      const now = document.activeElement;
      const orphaned = !now || now === document.body || !!panelRef.current?.contains(now);
      if (orphaned && opener?.isConnected) opener.focus({ preventScroll: true });
    };
  }, [open, panelRef]);
}
