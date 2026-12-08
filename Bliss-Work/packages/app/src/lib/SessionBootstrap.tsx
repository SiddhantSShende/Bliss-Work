import { useEffect, useState } from "react";
import { useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import type { PlatformConfig } from "../platform";
import { useSession } from "../store/session";
import { refreshSessionDetailed, resetRefreshCooldown } from "./refresh";
import { requestSession } from "./authChannel";
import { markBootstrapped } from "./authPhase";
import { startTiming } from "./navPerf";

/** How long the bare "Loading…" may stand alone before it says what it is waiting for. */
export const SLOW_AFTER_MS = 5_000;

/** Pauses before the bootstrap's own automatic retries after a 503 — one retry per
 *  entry, then it stops and offers [Try again]. Each is longer than the refresh
 *  module's 3 s burst cooldown so the retry really reaches the network. */
export const UNAVAILABLE_RETRY_DELAYS_MS = [3_500, 7_000, 14_000] as const;

type Stage = "loading" | "slow" | "offline" | "unconfirmed" | "unavailable";

/**
 * On load, try to restore a session via the refresh cookie — and say so if that
 * is taking long or cannot be decided.
 *
 * This is the ONE request that gates the whole app (nothing renders behind it),
 * and it can legitimately take 30 s (its abort timer) when the auth host accepts
 * the connection and goes silent. Before, that was a bare "Loading…" for as long
 * as it took, then a silent drop to the sign-in screen.
 *
 * ── What the user is told, and what they are offered ─────────────────────────
 *   0–5 s       "Loading…" (unchanged)
 *   5 s – done  "Still connecting to the server…". No button: the one request is
 *               still in flight, and a second would race it.
 *   offline     Nothing was sent (the browser reports itself offline), so asking
 *               again cannot do any harm: [Try again].
 *   unconfirmed The request may have been processed and its answer lost. The refresh
 *               token ROTATES, so the server may hold a new one we never saw, and
 *               presenting the old one again is what reuse detection treats as theft
 *               (see RefreshOutcome in ./refresh). So there is deliberately NO retry
 *               and no automatic replay — only [Sign in again], a fresh credential
 *               check that starts a new session family. This is what used to happen
 *               silently; it now says why.
 *   unavailable The auth service answered 503 — it is down or restarting, and nothing
 *               was rotated (see RefreshOutcome). The session is NOT in question, so
 *               this is neither the sign-in screen nor "Sign in again": the page stays
 *               exactly where it is (the URL is untouched; the app simply is not shown
 *               yet), the app retries on its own a bounded number of times
 *               (UNAVAILABLE_RETRY_DELAYS_MS), and then offers [Try again].
 *   anything else (signed out, session ended, refused) → straight to the app / sign-in
 *               exactly as before.
 */
export function SessionBootstrap({ config, children }: { config: PlatformConfig; children: React.ReactNode }) {
  const { t } = useTranslation("common");
  const status = useSession((s) => s.status);
  // The Admin Panel surface (routes/AdminLogin.tsx, AdminDashboard.tsx) has no
  // org, no `users` row, and no refresh-token cookie to rotate — it is a
  // wholly separate credential (see auth-svc/app/routes/super_admin.py). Before
  // this check, EVERY load of an admin route sat behind this component's own
  // refresh call below (an attempt to refresh a session that was
  // never going to exist on this path), showing a blocking "Loading…" screen
  // ahead of anything that route renders.
  const { pathname } = useLocation();
  const isAdminRoute =
    pathname === "/admin" || pathname.startsWith("/admin/") || pathname.startsWith("/super-admin");
  const [ready, setReady] = useState(isAdminRoute);
  const [stage, setStage] = useState<Stage>("loading");
  // Bumped only by the user, only from the "offline" screen (nothing was sent).
  const [attempt, setAttempt] = useState(0);
  // True while the automatic 503 retries are still pending (the screen says
  // "Retrying…"); false once they are spent and only the button is left.
  const [autoRetrying, setAutoRetrying] = useState(false);

  useEffect(() => {
    if (isAdminRoute) return;
    let alive = true;
    let sleepTimer: ReturnType<typeof setTimeout> | undefined;
    setStage("loading");
    setAutoRetrying(false);
    // A button press is a decision to ask again now, not a burst to be damped.
    if (attempt > 0) resetRefreshCooldown();
    const slowTimer = setTimeout(() => alive && setStage((s) => (s === "loading" ? "slow" : s)), SLOW_AFTER_MS);
    // `auth:bootstrap`: mount → the app is allowed to render (or a recovery screen
    // is shown). Includes the peer-session wait, the lock wait and the refresh.
    const timing = startTiming("auth:bootstrap");
    (async () => {
      // The Electron meeting window's own credential IPC is deliberately
      // gated to the main window only (see fromMainWindow in
      // apps/desktop/src/main/index.ts) — so before asking the server for
      // anything, wait for the main window to mirror its already-live
      // session over the BroadcastChannel. This settles BEFORE
      // the refresh runs, which is what lets its own getRecentSession()
      // check (lib/refresh.ts) find it instead of racing it and rotating
      // the shared refresh token a second time.
      if (config.bootstrapFromPeerSession) await requestSession();
      // Single-flight: dedupes the StrictMode double-invoke so the rotating
      // refresh token isn't consumed twice (which would revoke the session).
      const ask = () => refreshSessionDetailed(config.authBase, config.persistToken, config.getRefreshToken);
      let { session, outcome } = await ask();
      clearTimeout(slowTimer);
      // 503: wait it out, a bounded number of times. Nothing here touches the
      // session store or the route.
      for (const delay of UNAVAILABLE_RETRY_DELAYS_MS) {
        if (!alive || outcome !== "unavailable") break;
        setStage("unavailable");
        setAutoRetrying(true);
        await new Promise<void>((resolve) => {
          sleepTimer = setTimeout(resolve, delay);
        });
        if (!alive) return;
        resetRefreshCooldown();
        ({ session, outcome } = await ask());
      }
      if (outcome === "unavailable") {
        timing(false);
        if (alive) {
          setStage("unavailable");
          setAutoRetrying(false);
        }
        return;
      }
      timing(true);
      if (outcome === "offline" || outcome === "ambiguous") {
        // Decided by the user, not by us: leave the session store untouched.
        if (alive) setStage(outcome === "offline" ? "offline" : "unconfirmed");
        return;
      }
      if (!session) useSession.getState().clear();
      markBootstrapped();
      if (alive) setReady(true);
    })();
    return () => {
      alive = false;
      clearTimeout(slowTimer);
      clearTimeout(sleepTimer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt]);

  if (isAdminRoute) return <>{children}</>;
  if (ready && status !== "loading") return <>{children}</>;

  if (stage === "unavailable") {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
        <div className="text-base font-semibold">{t("connection.unavailableTitle")}</div>
        <div className="max-w-sm text-sm text-muted">{t("connection.unavailableHint")}</div>
        {autoRetrying ? (
          <div role="status" className="text-xs text-muted">
            {t("connection.unavailableRetrying")}
          </div>
        ) : (
          <button
            type="button"
            onClick={() => setAttempt((n) => n + 1)}
            className="mt-1 rounded-md bg-surface-2 px-3 py-1.5 text-xs font-medium hover:bg-surface-3"
          >
            {t("connection.tryAgain")}
          </button>
        )}
      </div>
    );
  }

  if (stage === "offline" || stage === "unconfirmed") {
    const offline = stage === "offline";
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center">
        <div className="text-base font-semibold">{t(offline ? "connection.offlineTitle" : "connection.unconfirmedTitle")}</div>
        <div className="max-w-sm text-sm text-muted">{t(offline ? "connection.offlineHint" : "connection.unconfirmedHint")}</div>
        <button
          type="button"
          onClick={() => {
            if (offline) return setAttempt((n) => n + 1);
            useSession.getState().clear();
            markBootstrapped();
            setReady(true);
          }}
          className="mt-1 rounded-md bg-surface-2 px-3 py-1.5 text-xs font-medium hover:bg-surface-3"
        >
          {t(offline ? "connection.tryAgain" : "connection.signInAgain")}
        </button>
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col items-center justify-center gap-1 text-[var(--color-muted)]">
      <div>{t("loading")}</div>
      {stage === "slow" && (
        <div role="status" className="text-center text-xs">
          {t("connection.stillConnecting")} {t("connection.stillConnectingHint")}
        </div>
      )}
    </div>
  );
}
