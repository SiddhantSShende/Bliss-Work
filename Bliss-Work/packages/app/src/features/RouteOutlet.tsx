import { Suspense, useEffect, useLayoutEffect, useState } from "react";
import { Outlet, useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { ErrorBoundary } from "./ErrorBoundary";
import { ChunkLoadError, resetFailedChunks } from "../lib/lazyRoute";
import { endNav, setActiveModule } from "../lib/navPerf";
import { useNavPending } from "../lib/navPending";

/** Show feedback only if a module is still pending after this. A cold chunk is a
 *  frame or two; a bar that flashes and vanishes reads as jank. */
const FEEDBACK_DELAY_MS = 400;

/**
 * Where a module's page renders inside the app shell.
 *
 * ── Why this has its own Suspense and boundary ──────────────────────────────
 * Every module is a lazy chunk. With the only Suspense above AppShell, a chunk
 * that never arrived took the WHOLE window with it: after the 15 s deadline the
 * rail, top bar and all were replaced by one error screen. Here a failed module
 * costs the content pane only; the rail stays clickable, so the user can always
 * go elsewhere.
 *
 * ── Why the Suspense is NOT keyed ───────────────────────────────────────────
 * It is tempting to key it on the module so a switch always shows a fallback.
 * Don't: react-router applies a navigation in a transition, so with an
 * un-keyed boundary React keeps the previous page on screen until the next one
 * is ready — a switch that costs ~45 ms shows no intermediate state at all.
 * Keyed, every switch commits a fallback and React then holds the reveal back
 * ~300 ms (its fallback throttle): measured 43 ms → 327 ms median on a
 * first visit, prefetched or not. The price of the fast path is that a stuck
 * module looks frozen, which {@link NavProgress} answers instead.
 *
 * Only chunk-load failures are handled here. Anything else is re-thrown to the
 * route boundary above, which is where it always went.
 */
export function RouteOutlet() {
  const { pathname } = useLocation();
  // A LAYOUT effect: it must run before the page's own (passive) effects start
  // its queries, so those are attributed to this module and not the last one.
  useLayoutEffect(() => setActiveModule(moduleOf(pathname)), [pathname]);
  return (
    <ErrorBoundary
      resetKey={pathname}
      onReset={resetFailedChunks}
      fallback={({ error, reset }) => <ChunkErrorOrRethrow error={error} reset={reset} />}
    >
      <NavProgress />
      <Suspense fallback={<DelayedLoading />}>
        <Outlet />
        <NavCommitted pathname={pathname} />
      </Suspense>
    </ErrorBoundary>
  );
}

/** A thin bar across the top of the window while a module switch is waiting on
 *  its code (see lib/navPending). Nothing is drawn for a switch that finishes
 *  inside FEEDBACK_DELAY_MS. */
function NavProgress() {
  const { t } = useTranslation("common");
  const pending = useNavPending();
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!pending) return setVisible(false);
    const id = setTimeout(() => setVisible(true), FEEDBACK_DELAY_MS);
    return () => clearTimeout(id);
  }, [pending]);
  if (!visible) return null;
  return (
    <div
      role="progressbar"
      aria-busy="true"
      aria-label={t("loading")}
      className="pointer-events-none fixed inset-x-0 top-0 z-[200] h-0.5 animate-pulse bg-accent"
    />
  );
}

/** `/app/tasks/allocated` → `tasks`: the module a path belongs to. */
function moduleOf(pathname: string): string {
  return pathname.split("/")[2] ?? "";
}

/** Mounts only once everything above it in this boundary has resolved, so its
 *  effect marks the moment the module's page was actually on screen. */
function NavCommitted({ pathname }: { pathname: string }) {
  useEffect(() => endNav(moduleOf(pathname)), [pathname]);
  return null;
}

/** The pane while its FIRST module loads (no previous page to keep on screen). */
function DelayedLoading() {
  const { t } = useTranslation("common");
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const id = setTimeout(() => setVisible(true), FEEDBACK_DELAY_MS);
    return () => clearTimeout(id);
  }, []);
  return (
    <div className="flex h-full w-full items-center justify-center text-sm text-muted" aria-busy="true" role="status">
      {visible ? t("loading") : null}
    </div>
  );
}

function ChunkErrorOrRethrow({ error, reset }: { error: Error; reset: () => void }) {
  const { t } = useTranslation("common");
  // Not ours: hand it to the next boundary up, exactly as if this one did not exist.
  if (!(error instanceof ChunkLoadError)) throw error;
  return (
    <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
      <div className="text-base font-semibold">{t("errorBoundary.title")}</div>
      <div className="rounded bg-surface-2 px-2 py-1 font-mono text-[11px] text-muted">{error.message}</div>
      {/* A stalled chunk may still arrive, so asking again in place can work.
          A failed one is cached as failed by the browser until the document
          reloads — see ChunkLoadError. */}
      <button
        type="button"
        onClick={error.kind === "timeout" ? reset : () => window.location.reload()}
        className="mt-2 rounded-md bg-surface-2 px-3 py-1.5 text-xs font-medium hover:bg-surface-3"
      >
        {t("errorBoundary.retry")}
      </button>
    </div>
  );
}
