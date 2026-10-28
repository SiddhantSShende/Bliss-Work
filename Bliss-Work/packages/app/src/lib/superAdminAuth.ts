/**
 * Super Admin session — deliberately separate from the normal multi-tenant
 * session in store/session.ts. There is no `users` row behind this
 * credential (see auth-svc/app/routes/super_admin.py), so it cannot be
 * shaped like an ordinary org session, and it must never be mixed into the
 * same store: a Super Admin token carries `roles: ["super_admin"]` only,
 * which the normal session's org-scoped UI (workspace switcher, members,
 * billing) is not written to handle.
 *
 * Kept in sessionStorage, not localStorage: this is a highly-privileged,
 * short-lived credential (see SUPER_ADMIN_SESSION_TTL_SECONDS) with no
 * refresh token to rotate it, so there is no reason for it to outlive the
 * browser tab.
 */
const STORAGE_KEY = "blisswork.super_admin_token";

/**
 * How long an admin auth round-trip may take before the UI stops waiting.
 *
 * Without this, a request that is accepted but never answered (a hung proxy,
 * a backend stuck on its own JWKS fetch, a sleeping laptop's queued socket)
 * leaves the dashboard's `checking` flag false forever — the permanent
 * "Loading…" this module's callers must never produce. Kept short enough to
 * feel like an error rather than a stall, long enough for a genuinely slow
 * service, and well under the token's one-hour lifetime.
 */
const SESSION_CHECK_TIMEOUT_MS = 10_000;
const LOGIN_TIMEOUT_MS = 15_000;

export function getSuperAdminToken(): string | null {
  try {
    return sessionStorage.getItem(STORAGE_KEY);
  } catch {
    return null;
  }
}

export function setSuperAdminToken(token: string): void {
  try {
    sessionStorage.setItem(STORAGE_KEY, token);
  } catch {
    // Storage unavailable (private browsing, blocked site data) — the caller
    // still has the token in memory for this page load; it just won't
    // survive a refresh. Nothing to recover from here.
  }
}

export function clearSuperAdminToken(): void {
  try {
    sessionStorage.removeItem(STORAGE_KEY);
  } catch {
    // See setSuperAdminToken.
  }
}

export class SuperAdminAuthError extends Error {
  constructor(
    public status: number,
    message: string,
  ) {
    super(message);
  }
}

/**
 * Run `fetch` with a hard deadline. AbortSignal.timeout is not used because
 * this package still targets browser versions where it is missing; the
 * controller also lets a caller cancel when its component unmounts.
 */
async function fetchWithTimeout(
  input: string,
  init: RequestInit,
  timeoutMs: number,
  externalSignal?: AbortSignal,
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  const forwardAbort = () => controller.abort();
  if (externalSignal) {
    if (externalSignal.aborted) controller.abort();
    else externalSignal.addEventListener("abort", forwardAbort, { once: true });
  }
  try {
    return await fetch(input, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
    externalSignal?.removeEventListener("abort", forwardAbort);
  }
}

/**
 * Outcome of re-checking a token against the server.
 *
 * The distinction matters: `unauthenticated` is a definitive 401/403 and the
 * token should be discarded, while `unavailable` (timeout, DNS/connection
 * failure, 5xx, malformed body) says nothing about the credential. Treating
 * the latter as a logout is how a transient 503 used to throw away a session
 * that had just been issued.
 */
export type SuperAdminSessionCheck =
  | { status: "authenticated"; email: string }
  | { status: "unauthenticated" }
  | { status: "unavailable"; message: string };

/**
 * Deliberately a plain `fetch`, not the shared ApiClient: that client is
 * wired to ONE `getToken()` (the normal org session) and retries 401s by
 * refreshing it — neither applies here, and routing this through it would
 * mean teaching it about a second, unrelated credential.
 */
export async function superAdminLogin(
  authBase: string,
  email: string,
  password: string,
): Promise<{ accessToken: string; expiresIn: number; email: string }> {
  let res: Response;
  try {
    res = await fetchWithTimeout(
      `${authBase}/auth/super-admin/login`,
      {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ email, password }),
      },
      LOGIN_TIMEOUT_MS,
    );
  } catch (err) {
    // A timed-out login must release the form's busy state too. status 0 is
    // not a real HTTP status; AdminLogin's messageFor() maps it to the
    // "unable to reach the server" branch.
    if (err instanceof DOMException && err.name === "AbortError") {
      throw new SuperAdminAuthError(0, "login timed out");
    }
    throw err;
  }
  if (!res.ok) {
    const body = await res.json().catch(() => null);
    // auth-svc's canonical error envelope is {error:{message}}, while some
    // FastAPI errors in this codebase still use a bare {detail}. Accept both
    // so callers get the server's message when it is safe to show.
    const message = body?.detail ?? body?.error?.message ?? "login failed";
    throw new SuperAdminAuthError(res.status, message);
  }
  return res.json();
}

/**
 * Re-checks the current token against the SERVER — never trusts sessionStorage
 * alone. Bounded by SESSION_CHECK_TIMEOUT_MS so a request that never settles
 * becomes an error state instead of an endless spinner.
 */
export async function checkSuperAdminSession(
  authBase: string,
  token: string,
  opts: { timeoutMs?: number; signal?: AbortSignal } = {},
): Promise<SuperAdminSessionCheck> {
  const timeoutMs = opts.timeoutMs ?? SESSION_CHECK_TIMEOUT_MS;
  try {
    const res = await fetchWithTimeout(
      `${authBase}/auth/super-admin/me`,
      {
        headers: { Authorization: `Bearer ${token}` },
        // Never let a cached 200 from a previous token make a revoked session
        // look alive, or a cached 401 keep a newly issued token out.
        cache: "no-store",
      },
      timeoutMs,
      opts.signal,
    );
    if (res.status === 401 || res.status === 403) return { status: "unauthenticated" };
    if (!res.ok) {
      return {
        status: "unavailable",
        message: `The admin service is unavailable (HTTP ${res.status}).`,
      };
    }

    let body: unknown;
    try {
      body = await res.json();
    } catch {
      // A 200 with an unreadable/empty body is a broken response, not proof
      // that the token is invalid — keep the token and let the user retry.
      return {
        status: "unavailable",
        message: "The admin service returned an unreadable response.",
      };
    }
    const email =
      typeof body === "object" && body !== null && "email" in body
        ? (body as { email?: unknown }).email
        : undefined;
    if (typeof email !== "string" || email.length === 0) {
      return {
        status: "unavailable",
        message: "The admin service returned an incomplete response.",
      };
    }
    return { status: "authenticated", email };
  } catch (err) {
    const timedOut = err instanceof DOMException && err.name === "AbortError";
    return {
      status: "unavailable",
      message: timedOut
        ? "The admin service did not respond in time."
        : "Unable to reach the admin service. Check your connection and try again.",
    };
  }
}

/** Backwards-compatible convenience wrapper: email on success, null for both
 *  a rejected session and a failed check. Callers that need to tell those
 *  apart (the dashboard) use checkSuperAdminSession directly. */
export async function superAdminMe(authBase: string, token: string): Promise<string | null> {
  const result = await checkSuperAdminSession(authBase, token);
  return result.status === "authenticated" ? result.email : null;
}
