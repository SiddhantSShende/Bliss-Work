import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { Eye, EyeOff, Lock, Mail, ShieldCheck } from "lucide-react";
import { Button, Input } from "@taskboard/ui";
import { useRuntime } from "../lib/runtime";
import "../features/admin/adminTheme.css";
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
  const [showPassword, setShowPassword] = useState(false);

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
    <div data-admin-theme="dark" className="admin-theme-root admin-login-theme">
      <div className="relative flex min-h-screen w-full items-center justify-center overflow-hidden px-4 py-8 sm:px-6">
        {/* Decorative light + grid only — no content, so the card remains the whole page. */}
        <div
          aria-hidden
          className="pointer-events-none absolute inset-0 bg-[radial-gradient(circle_at_1px_1px,rgba(255,255,255,0.05)_1px,transparent_0)] [background-size:28px_28px] opacity-40"
        />
        <div
          aria-hidden
          className="pointer-events-none absolute -left-32 top-[-10%] h-[420px] w-[420px] rounded-full bg-accent/20 blur-[130px]"
        />
        <div
          aria-hidden
          className="pointer-events-none absolute -right-28 bottom-[-15%] h-[460px] w-[460px] rounded-full bg-accent/15 blur-[140px]"
        />
        <div
          aria-hidden
          className="pointer-events-none absolute inset-0 bg-gradient-to-b from-transparent via-transparent to-black/40"
        />

        <main className="relative w-full max-w-[420px]">
          <div className="mb-7 flex flex-col items-center gap-3">
            <div className="flex h-12 w-12 items-center justify-center rounded-2xl border border-accent/30 bg-accent/10 shadow-[0_0_30px_-4px_var(--color-accent)]">
              <ShieldCheck size={24} className="text-accent" aria-hidden />
            </div>
            <div className="text-center">
              <h1 className="text-[22px] font-semibold tracking-[-0.02em] text-fg sm:text-[24px]">
                BlissWork Admin Panel
              </h1>
              <p className="mt-1 text-[13px] text-muted">Sign in with your Super Admin credentials</p>
            </div>
          </div>

          <div className="rounded-2xl border border-border bg-surface p-6 shadow-[0_40px_120px_-32px_rgba(0,0,0,0.6)] backdrop-blur-2xl sm:p-8">
            <form onSubmit={submit} className="flex flex-col gap-4">
              <div className="flex flex-col gap-1.5">
                <label htmlFor="admin-login-email" className="text-[13px] font-medium text-muted">
                  Email
                </label>
                <div className="relative">
                  <Mail
                    size={17}
                    className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted transition-colors"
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
                    className="h-12 border-border bg-surface-2 pl-11 text-[15px] text-fg placeholder:text-muted transition-all duration-150 focus-visible:border-accent focus-visible:bg-surface-2 focus-visible:ring-2 focus-visible:ring-accent/25"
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
                    type={showPassword ? "text" : "password"}
                    value={form.password}
                    onChange={(e) => update("password", e.target.value)}
                    autoComplete="current-password"
                    placeholder="••••••••"
                    required
                    aria-invalid={Boolean(error)}
                    aria-describedby={error ? "admin-login-error" : undefined}
                    data-custom-reveal=""
                    className="h-12 border-border bg-surface-2 pl-11 pr-11 text-[15px] text-fg placeholder:text-muted transition-all duration-150 focus-visible:border-accent focus-visible:bg-surface-2 focus-visible:ring-2 focus-visible:ring-accent/25"
                  />
                  <button
                    type="button"
                    onClick={() => setShowPassword((v) => !v)}
                    aria-label={showPassword ? "Hide password" : "Show password"}
                    className="absolute right-3.5 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-accent-strong"
                  >
                    {showPassword ? <EyeOff size={17} aria-hidden /> : <Eye size={17} aria-hidden />}
                  </button>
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

              <Button
                type="submit"
                loading={busy}
                size="lg"
                className="mt-1 h-12 w-full text-[15px] font-medium shadow-[0_8px_30px_-8px_var(--color-accent)] transition-transform duration-150 hover:-translate-y-[1px] active:translate-y-0"
              >
                {busy ? "Logging in…" : "Log in"}
              </Button>
            </form>
          </div>
        </main>
      </div>
    </div>
  );
}
