import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Lock, Mail } from "lucide-react";
import { Button, Input } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import { AdminThemeProvider } from "../features/admin/adminTheme";
import {
  SuperAdminAuthError,
  checkSuperAdminSession,
  clearSuperAdminToken,
  getSuperAdminToken,
  setSuperAdminToken,
  superAdminLogin,
} from "../lib/superAdminAuth";

/**
 * /admin/login — the dedicated Admin Panel entry point.
 *
 * Deliberately NOT rendered through AuthLayout. That layout is the normal
 * multi-tenant sign-in surface and brings the marketing hero, quotes, language
 * switcher, "create a workspace" prompt and desktop-download panel with it.
 * None of that belongs to a single operator credential configured server-side
 * (see auth-svc/app/routes/super_admin.py), so this page is entirely its own:
 * one centred card, email, password, submit, and an inline error.
 *
 * The credential itself is unchanged and still fully verified by auth-svc.
 * There is no CAPTCHA/MFA bypass here: the Super Admin endpoint has no CAPTCHA
 * by design (there is no public registration flow for it to protect), and this
 * page only calls the real POST /auth/super-admin/login endpoint.
 */
export function AdminLogin() {
  const { config } = useRuntime();
  const nav = useNavigate();
  const [form, setForm] = useState({ email: "", password: "" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // A tab that already holds a valid admin token skips the form. The token is
  // re-checked against the server rather than trusted from sessionStorage.
  // A definitive rejection clears it; a network/timeout failure leaves it in
  // place and simply shows the form, so a flaky backend cannot silently
  // discard a still-valid session.
  useEffect(() => {
    const existing = getSuperAdminToken();
    if (!existing) return;
    let cancelled = false;
    void checkSuperAdminSession(config.authBase, existing).then((result) => {
      if (cancelled) return;
      if (result.status === "authenticated") {
        nav("/admin/dashboard", {
          replace: true,
          state: { justLoggedIn: true, email: result.email },
        });
      } else if (result.status === "unauthenticated") {
        clearSuperAdminToken();
      }
    });
    return () => {
      cancelled = true;
    };
  }, [config.authBase, nav]);

  const messageFor = (err: unknown): string => {
    if (err instanceof SuperAdminAuthError) {
      if (err.status === 401) return "Invalid email or password.";
      if (err.status === 403) {
        return "This sign-in was blocked. Open the Admin Panel from the site's own URL and try again.";
      }
      if (err.status === 429) return "Too many login attempts. Wait a minute and try again.";
      if (err.status === 503) return "Admin login is not configured on this server.";
      if (err.status >= 500) return "The admin service is unavailable. Please try again.";
    }
    return "Unable to reach the server. Check your connection and try again.";
  };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setError(null);
    setBusy(true);
    try {
      const session = await superAdminLogin(config.authBase, form.email.trim(), form.password);
      setSuperAdminToken(session.accessToken);
      // The login response is this server's authorization, issued seconds ago.
      // The dashboard may render immediately; direct visits still re-check /me.
      nav("/admin/dashboard", {
        replace: true,
        state: { justLoggedIn: true, email: session.email },
      });
    } catch (err) {
      setError(messageFor(err));
    } finally {
      // Also reached when navigation succeeds (the component unmounts right
      // after), so the form can never be left in a permanently busy state.
      setBusy(false);
    }
  };

  const update = (field: "email" | "password", value: string) => {
    setForm((f) => ({ ...f, [field]: value }));
    if (error) setError(null);
  };

  return (
    <AdminThemeProvider>
      <div className="relative flex min-h-screen w-full items-center justify-center overflow-hidden px-4 py-8 sm:px-6">
        {/* Decorative light only — no content, so the card remains the whole page. */}
        <div
          aria-hidden
          className="pointer-events-none absolute -left-28 top-1/4 h-72 w-72 rounded-full bg-accent/10 blur-[110px]"
        />
        <div
          aria-hidden
          className="pointer-events-none absolute -right-24 bottom-0 h-80 w-80 rounded-full bg-accent/10 blur-[120px]"
        />

        <main className="relative w-full max-w-[420px]">
          <div className="rounded-2xl border border-border bg-surface p-6 shadow-[0_30px_90px_-24px_rgba(0,0,0,0.25)] backdrop-blur-2xl sm:p-8">
            <h1 className="text-center text-[26px] font-semibold tracking-[-0.02em] text-fg sm:text-[28px]">
              BlissWork Admin Panel
            </h1>

            <form onSubmit={submit} className="mt-7 flex flex-col gap-4">
              <div className="flex flex-col gap-1.5">
                <label htmlFor="admin-login-email" className="text-[13px] font-medium text-muted">
                  Email
                </label>
                <div className="relative">
                  <Mail
                    size={17}
                    className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted"
                    aria-hidden
                  />
                  <Input
                    id="admin-login-email"
                    type="email"
                    value={form.email}
                    onChange={(e) => update("email", e.target.value)}
                    autoComplete="username"
                    autoCapitalize="none"
                    autoCorrect="off"
                    spellCheck={false}
                    autoFocus
                    required
                    aria-invalid={Boolean(error)}
                    aria-describedby={error ? "admin-login-error" : undefined}
                    className="h-12 border-border bg-surface-2 pl-11 text-[15px] text-fg placeholder:text-muted focus-visible:border-accent focus-visible:ring-accent/25"
                  />
                </div>
              </div>

              <div className="flex flex-col gap-1.5">
                <label htmlFor="admin-login-password" className="text-[13px] font-medium text-muted">
                  Password
                </label>
                <div className="relative">
                  <Lock
                    size={17}
                    className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted"
                    aria-hidden
                  />
                  <Input
                    id="admin-login-password"
                    type="password"
                    value={form.password}
                    onChange={(e) => update("password", e.target.value)}
                    autoComplete="current-password"
                    placeholder="••••••••"
                    required
                    aria-invalid={Boolean(error)}
                    aria-describedby={error ? "admin-login-error" : undefined}
                    className="h-12 border-border bg-surface-2 pl-11 text-[15px] text-fg placeholder:text-muted focus-visible:border-accent focus-visible:ring-accent/25"
                  />
                </div>
              </div>

              {error && (
                <p
                  id="admin-login-error"
                  role="alert"
                  className="rounded-lg border border-danger/30 bg-danger/10 px-3 py-2 text-[13px] leading-snug text-danger"
                >
                  {error}
                </p>
              )}

              <Button type="submit" loading={busy} size="lg" className="mt-1 h-12 w-full text-[15px]">
                {busy ? "Logging in…" : "Super Admin Login"}
              </Button>
            </form>
          </div>
        </main>
      </div>
    </AdminThemeProvider>
  );
}
