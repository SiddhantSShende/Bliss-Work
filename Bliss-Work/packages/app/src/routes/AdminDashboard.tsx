import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Button, Card, Spinner } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import {
  checkSuperAdminSession,
  clearSuperAdminToken,
  getSuperAdminToken,
} from "../lib/superAdminAuth";
import { AdminApi } from "../features/admin/api";
import { AdminPanel } from "../features/admin/AdminPanel";
import { AdminThemeProvider } from "../features/admin/adminTheme";

interface NavState {
  /** Set by AdminLogin right after a successful POST /auth/super-admin/login
   *  — that response IS this session's authorization, issued moments ago, so
   *  this mount renders immediately instead of blocking on a redundant
   *  round-trip to re-prove it. Absent on a direct navigation or a refresh
   *  (e.g. a bookmarked URL, a reopened tab), which still block on the /me
   *  check below: there is no fresh server response to trust in that case,
   *  only what sits in sessionStorage, and that always gets re-verified
   *  before anything protected renders. */
  justLoggedIn?: boolean;
  email?: string;
}

type CheckPhase = "checking" | "ready" | "error";

/**
 * /admin/dashboard — the Admin Panel.
 *
 * The route is outside /app on purpose: a Super Admin is a single
 * platform-wide operator credential with no org membership and no normal
 * user session. Auth-gating happens here rather than through RequireAuth so
 * the token is checked against the SERVER on every direct visit.
 *
 * Every protected action in the panel still goes through its own server-side
 * authorization (`/admin/v1` requires `super_admin`); hiding a nav item is not
 * an authorization control.
 */
export function AdminDashboard() {
  const { config } = useRuntime();
  const nav = useNavigate();
  const location = useLocation();
  const navState = location.state as NavState | null;
  const [email, setEmail] = useState<string | null>(
    navState?.justLoggedIn ? (navState.email ?? null) : null,
  );
  const [phase, setPhase] = useState<CheckPhase>(
    navState?.justLoggedIn ? "ready" : "checking",
  );
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [token] = useState<string | null>(() => getSuperAdminToken());
  // True only for the very first check after a login that just succeeded.
  // A failure there is a redundant-check failure, not proof the token is bad,
  // so it must not replace the panel with an error screen. A retry (attempt
  // > 0) is a real user-initiated check and reports errors normally.
  const freshSessionRef = useRef(Boolean(navState?.justLoggedIn));

  const logout = useCallback(() => {
    clearSuperAdminToken();
    nav("/admin/login", { replace: true });
  }, [nav]);

  const api = useMemo(
    () => (token ? new AdminApi(config.authBase, token, logout) : null),
    [token, config.authBase, logout],
  );

  useEffect(() => {
    const currentToken = getSuperAdminToken();
    if (!currentToken) {
      nav("/admin/login", { replace: true });
      return;
    }

    let cancelled = false;
    const controller = new AbortController();
    const wasFreshLogin = freshSessionRef.current;

    void checkSuperAdminSession(config.authBase, currentToken, { signal: controller.signal }).then(
      (result) => {
        if (cancelled) return;
        // The first check has now settled; later retries are not a fresh login.
        freshSessionRef.current = false;

        if (result.status === "authenticated") {
          setEmail(result.email);
          setError(null);
          setPhase("ready");
          return;
        }
        if (result.status === "unauthenticated") {
          // Definitive 401/403 — the token is expired or revoked. Clearing it
          // first is what prevents a dashboard → login → dashboard loop.
          clearSuperAdminToken();
          nav("/admin/login", { replace: true });
          return;
        }
        // Timeout / network / 5xx / malformed body. Keep the token: it may
        // still be perfectly valid, and discarding it would log the operator
        // out over a transient backend problem.
        if (wasFreshLogin) {
          // The login response itself was the server's authorization moments
          // ago; this redundant check failing says nothing new. Keep showing
          // the panel, and let protected actions enforce their own auth.
          setPhase("ready");
          return;
        }
        setError(result.message);
        setPhase("error");
      },
    );

    return () => {
      cancelled = true;
      controller.abort();
    };
  }, [attempt, config.authBase, nav]);

  let content: ReactNode;
  if (phase === "checking") {
    content = (
      <div
        className="flex min-h-screen items-center justify-center gap-2 bg-bg text-sm text-muted"
        role="status"
        aria-label="Checking admin session"
      >
        <Spinner />
        <span>Loading…</span>
      </div>
    );
  } else if (phase === "error" || !api) {
    content = (
      <div className="flex min-h-screen items-center justify-center bg-bg p-6">
        <Card className="w-full max-w-lg p-6" role="alert">
          <h1 className="text-lg font-semibold text-fg">Couldn&apos;t load the Admin Panel</h1>
          <p className="mt-2 text-sm text-muted">
            {error ?? "The admin service did not respond."}
          </p>
          <p className="mt-2 text-sm text-muted">
            Your session has not been cleared. Retry the request, or sign in again.
          </p>
          <div className="mt-5 flex flex-wrap gap-2">
            <Button
              onClick={() => {
                setError(null);
                setPhase("checking");
                setAttempt((n) => n + 1);
              }}
            >
              Try again
            </Button>
            <Button variant="subtle" onClick={logout}>
              Back to sign in
            </Button>
          </div>
        </Card>
      </div>
    );
  } else {
    content = <AdminPanel api={api} email={email ?? "Super Admin"} onLogout={logout} />;
  }

  return <AdminThemeProvider>{content}</AdminThemeProvider>;
}
