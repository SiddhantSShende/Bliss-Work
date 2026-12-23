/**
 * Focus for a NON-MODAL notice that interrupts (incoming call, "your meeting is starting",
 * "rejoin?", "update required"). Fixes the keyboard half of audit finding A-09: these are
 * `role="alertdialog"` but nothing ever moved focus into them, so a keyboard-only user had
 * to Tab through the whole page to reach Accept.
 *
 * The catch is that these appear at arbitrary moments: while someone is typing a message,
 * or in the middle of a live call. Yanking focus then would swallow keystrokes (a space
 * typed into the composer would "press" Accept) or park focus away from the call controls.
 * So by default focus moves ONLY when nothing in the page has it (focus is on <body>); if the
 * user is working somewhere, the notice announces itself through its live region instead
 * (callers render `role="alert"` / `role="status"` text) and stays one Tab-stop reachable.
 *
 * `always` is for a notice that REPLACES the app (UpdateRequiredGate): nothing else is usable.
 *
 * The primary action is whatever carries `data-notice-primary`.
 */
import { useEffect, useRef, type RefObject } from "react";

export function useNoticeFocus<T extends HTMLElement = HTMLDivElement>(
  active: boolean,
  options: { always?: boolean; key?: string } = {},
): RefObject<T | null> {
  const ref = useRef<T>(null);
  const { always = false, key } = options;
  useEffect(() => {
    if (!active) return;
    const current = document.activeElement;
    const idle = !current || current === document.body || current === document.documentElement;
    if (!always && !idle) return;
    ref.current?.querySelector<HTMLElement>("[data-notice-primary]")?.focus({ preventScroll: true });
  }, [active, always, key]);
  return ref;
}
