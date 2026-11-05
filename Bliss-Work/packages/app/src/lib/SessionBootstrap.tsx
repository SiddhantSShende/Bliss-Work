import { useEffect, useState } from "react";
import { useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import type { PlatformConfig } from "../platform";
import { useSession } from "../store/session";
import { refreshSessionDetailed } from "./refresh";
import { requestSession } from "./authChannel";

/** How long the bare "Loading…" may stand alone before it says what it is waiting for. */
export const SLOW_AFTER_MS = 5_000;

type Stage = "loading" | "slow" | "offline" | "unconfirmed";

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

  useEffect(() => {
    if (isAdminRoute) return;
    let alive = true;
    setStage("loading");
    const slowTimer = setTimeout(() => alive && setStage((s) => (s === "loading" ? "slow" : s)), SLOW_AFTER_MS);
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
      const { session, outcome } = await refreshSessionDetailed(
        config.authBase,
        config.persistToken,
        config.getRefreshToken,
      );
      clearTimeout(slowTimer);
      if (outcome === "offline" || outcome === "ambiguous") {
        // Decided by the user, not by us: leave the session store untouched.
        if (alive) setStage(outcome === "offline" ? "offline" : "unconfirmed");
        return;
      }
      if (!session) useSession.getState().clear();
      if (alive) setReady(true);
    })();
    return () => {
      alive = false;
      clearTimeout(slowTimer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [attempt]);

  if (isAdminRoute) return <>{children}</>;
  if (ready && status !== "loading") return <>{children}</>;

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
