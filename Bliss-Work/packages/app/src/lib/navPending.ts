import { useCallback, useEffect, useSyncExternalStore, useTransition } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { beginNav } from "./navPerf";

/**
 * Is a module switch waiting on its chunk?
 *
 * react-router applies a navigation inside a transition, so while the next
 * page's code is still arriving React keeps the PREVIOUS page on screen — which
 * is exactly what makes a fast switch feel instant (no fallback flash), and
 * exactly what makes a slow one look frozen. `useTransition`'s `isPending` is
 * true for precisely that window, and React itself drops it when a newer
 * navigation supersedes the stuck one, so it cannot be left stuck by a click
 * elsewhere the way a hand-rolled flag could. It is published here so the
 * content pane (RouteOutlet) can show progress without owning the click.
 */
let pending = false;
const listeners = new Set<() => void>();

function publish(next: boolean): void {
  if (next === pending) return;
  pending = next;
  listeners.forEach((l) => l());
}

export function useNavPending(): boolean {
  return useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    () => pending,
    () => false,
  );
}

/**
 * `useNavigate` for the rail: same navigation, but run as a tracked transition
 * whose pending state feeds {@link useNavPending}, and timed for navPerf.
 */
export function useTrackedNavigate(): (to: string) => void {
  const nav = useNavigate();
  const { pathname } = useLocation();
  const [isPending, startTransition] = useTransition();
  useEffect(() => {
    if (!isPending) return;
    publish(true);
    return () => publish(false);
  }, [isPending]);
  return useCallback(
    (to: string) => {
      const target = to.split("/")[2] ?? "";
      // Already inside this module: nothing lazy to wait for, nothing to time.
      if (target !== (pathname.split("/")[2] ?? "")) beginNav(target);
      startTransition(() => nav(to));
    },
    [nav, pathname],
  );
}
