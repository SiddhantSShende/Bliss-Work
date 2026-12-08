import { toast } from "sonner";
import { SessionDTO, logger } from "@taskboard/shared"; // SessionDTO is a value import: it's a Zod schema
import { useSession } from "../store/session";
import { broadcastSession, getRecentSession } from "./authChannel";
import i18n from "../i18n";
import { setAuthUnavailable, setRefreshing } from "./authPhase";
import { startTiming } from "./navPerf";

/**
 * Session refresh, deduped at THREE levels so a rotating refresh token is never
 * presented twice concurrently (reuse ⇒ the backend revokes the family ⇒ logout):
 *
 *   1. Per-tab single-flight (`inFlight`) — one network call per burst within a
 *      tab (StrictMode double-invoke, a WS re-auth racing the bootstrap, …).
 *   2. Cross-tab serialization via the Web Locks API — two TABS sharing the one
 *      refresh cookie are queued so they never refresh the same cookie value at
 *      once. The lock is held for the whole network round-trip, so by the time
 *      the next tab runs, the browser cookie store already holds the rotated
 *      token and that tab refreshes cleanly (or short-circuits, see #3).
 *   3. Cross-tab short-circuit — if a sibling tab broadcast a fresh session in
 *      the last few seconds (the concurrent-bootstrap case), adopt it instead of
 *      rotating the token again.
 *
 * Where Web Locks is unavailable (old Safari, non-secure context) it degrades to
 * just #1 + #3 — correctness for the common single-tab case is unaffected.
 */
let inFlight: Promise<RefreshResult> | null = null;

/**
 * How a refresh attempt ended — more than "got a session or not", because what
 * the caller may safely do next depends on whether the request could have been
 * processed:
 *
 *   ok          a session.
 *   terminal    the server ended this session (reused / expired / deactivated).
 *   rejected    the server answered and refused (e.g. no credential, 4xx). Nothing
 *               was rotated.
 *   offline     NO REQUEST WAS SENT: the browser reported itself offline, so
 *               nothing can have been rotated. The only outcome where asking again
 *               is provably safe.
 *   ambiguous   the request may have reached the server and been processed, but
 *               its answer is unusable or never arrived (connection reset, our 30 s
 *               abort, a 5xx, a 200 we could not read). The refresh token ROTATES,
 *               so the server may already hold a new one this client never saw.
 *               Replaying the old token is exactly what reuse detection treats as
 *               theft; the backend forgives ONE replay within 30 s of the original
 *               rotation (REFRESH_REPLAY_GRACE) and revokes the whole family on a
 *               second or a later one. There is no idempotency key, and our own
 *               abort fires at that 30 s edge, so no automatic or manual replay is
 *               offered: the safe way forward is a fresh sign-in.
 *   unavailable the auth service answered 503: it (or the edge in front of it) is
 *               not serving right now. Says NOTHING about the session — it is not a
 *               rejection and must never end one. Unlike the other 5xx it is safe to
 *               ask again, BY CONSTRUCTION ON THE SERVER: /auth/refresh does its whole
 *               rotation in ONE database transaction, so a 503 raised before COMMIT
 *               (pool exhausted, connection refused, any failure mid-transaction) leaves
 *               the old token exactly as it was; the edge returns 503 only when it never
 *               reached an upstream. A failure OF the commit itself — where Postgres may
 *               have applied it before the connection died — is deliberately answered 500
 *               `refresh_outcome_unknown`, i.e. `ambiguous` here, never 503 (both
 *               auth-svc implementations; see docs/AUTH_REMEDIATION/REFRESH_TRANSACTION_SAFETY.md).
 *               The retry is still bounded, because that guarantee is the server's, not
 *               the protocol's.
 *   superseded  the user signed in/out while it was in flight; the result was dropped.
 */
export type RefreshOutcome =
  | "ok"
  | "terminal"
  | "rejected"
  | "offline"
  | "ambiguous"
  | "unavailable"
  | "superseded";
export interface RefreshResult {
  session: SessionDTO | null;
  outcome: RefreshOutcome;
}
const done = (session: SessionDTO | null, outcome: RefreshOutcome): RefreshResult => ({ session, outcome });

/**
 * Set once the server says this session is over for good ('reused' — the token
 * family was revoked — or 'expired'). Two jobs:
 *
 *   1. Stop the loop. Every 401'd request retries once through refreshSession
 *      (ApiClient.req), and the presence poll fires every 20s on three screens,
 *      so a revoked family produced an endless drip of identical 401s: 26 in
 *      eight minutes in the incident that prompted this. Once dead, refresh
 *      answers null locally and touches the network no more.
 *   2. Tell the user. The app used to keep looking signed in while every request
 *      failed underneath it, because a failed refresh is USUALLY transient and
 *      is deliberately not destructive. A revoked family is not transient.
 */
let sessionDead = false;

/** Terminal codes from auth-svc's /auth/refresh (see service.py RefreshError).
 *  Anything else — a network blip, a missing cookie, a 5xx — stays
 *  non-destructive. 'deactivated' means an admin suspended or removed this
 *  membership: the session must end at the next refresh rather than linger
 *  until the ~15-minute access token expires. */
const TERMINAL_CODES = new Set(["unknown", "reused", "expired", "deactivated"]);

/** True once refresh has failed terminally; cleared by a successful login. */
export function isSessionDead(): boolean {
  return sessionDead;
}

/** `navigator.onLine` is trustworthy in one direction only: false means no
 *  network interface is up, while true says nothing about whether the internet
 *  is reachable. So it can veto a request, never approve one. */
export function isOffline(): boolean {
  return typeof navigator !== "undefined" && navigator.onLine === false;
}

/** Treat a token this close to expiry as already expired: the request would be
 *  in flight when it lapses. */
const EXPIRY_MARGIN_MS = 5_000;

const isStale = ({ accessToken, expiresAt }: { accessToken: string | null; expiresAt: number | null }) =>
  accessToken !== null && expiresAt !== null && expiresAt - Date.now() <= EXPIRY_MARGIN_MS;

/**
 * Make sure the access token in memory is one the server will still accept,
 * refreshing it first when it is not. Resolves false when there is no usable
 * token afterwards (signed out, offline, refresh failed), so a caller that can
 * afford to skip a request does that rather than send one certain to 401.
 *
 * Why this exists: after the machine sleeps, interval timers fire before the
 * proactive refresh timer (runtime.tsx) has caught up, and the ~15-minute token
 * has expired in the meantime. Every request then 401s, refreshes — often
 * before DNS is back — fails again, and the browser logs each of those to the
 * console however quietly the app handles them.
 *
 * `expiresAt` is measured against THIS device's clock (see store/session.ts),
 * so a skewed device clock cannot make a healthy token look stale.
 */
export async function ensureFreshSession(
  authBase: string,
  persist?: (token: string | null) => void,
  getRefreshToken?: () => Promise<string | null>,
): Promise<boolean> {
  if (isOffline()) return false;
  if (isStale(useSession.getState())) await refreshSession(authBase, persist, getRefreshToken);
  const session = useSession.getState();
  return session.accessToken !== null && !isStale(session);
}

/**
 * True when a request sent THIS instant can carry a live bearer: online, session
 * not known dead, a token in memory that is not (near-)expired. Pure — never
 * touches the network.
 *
 * For the unload paths (`pagehide` goodbyes) that cannot wait for, or survive, a
 * refresh: with an expired token those requests are guaranteed to 401 — the
 * browser logs each one — and the page is gone before a refresh could run. A
 * caller that gets false should skip the send and leave its data where it is
 * (the interval outbox is durable; the server's sweeper closes an unannounced
 * activity session).
 */
export function canSendAuthedNow(): boolean {
  if (isOffline() || sessionDead) return false;
  const s = useSession.getState();
  return s.accessToken !== null && !isStale(s);
}

// Any successful sign-in mints a NEW token family, so the breaker must open
// again. Subscribing here covers every entry point at once — login, onboarding,
// invite-accept, org switch — instead of relying on each one to remember.
useSession.subscribe((s) => {
  if (s.status === "authed") sessionDead = false;
});

// Bumped on every session-store mutation (sign-in, sign-out, a sibling tab's
// broadcast adoption) — see its one use below. Zustand's subscribe fires on
// every set() regardless of whether the values actually changed, which is
// exactly what we want: ANY intervening mutation invalidates a refresh that
// started before it.
let epoch = 0;
useSession.subscribe(() => {
  epoch += 1;
});

async function performRefresh(
  authBase: string,
  persist?: (token: string | null) => void,
  getRefreshToken?: () => Promise<string | null>,
): Promise<RefreshResult> {
  // Captured before anything that can yield to other code (the lock wait, the
  // fetch). If the user signs out — or signs in as someone else — while this
  // refresh is in flight, `epoch` moves and the stale result below is
  // discarded instead of resurrecting a session the user just left, or
  // clobbering the one they just started. See the check after the fetch.
  const startEpoch = epoch;

  // #3: a sibling tab just refreshed and broadcast its session while we were
  // queued on the lock — adopt it rather than rotating the cookie a second time.
  const recent = getRecentSession();
  if (recent) {
    useSession.getState().setSession({
      user: recent.user,
      accessToken: recent.accessToken,
      expiresIn: recent.expiresIn,
    });
    return done(recent, "ok");
  }

  try {
    // Electron only: the packaged renderer is on file://, so the SameSite=lax
    // refresh cookie is never attached to this cross-site request and the server
    // would 401 with "missing refresh token". /auth/refresh also reads the token
    // from the body, so the host hands it over explicitly. On web this is
    // undefined and the request is byte-for-byte what it always was — the cookie
    // stays HttpOnly and keeps its SameSite protection.
    const bodyToken = getRefreshToken ? await getRefreshToken().catch(() => null) : null;
    // Bounded like every other request in the app (ApiClient.req's identical
    // 30s abort) — this is the ONE fetch that gates SessionBootstrap's ready
    // flag (App.tsx), so an unbounded stall here doesn't just fail a refresh,
    // it leaves the whole app on "Loading…" forever. A timeout falls through
    // to the catch block below exactly like any other network failure.
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 30_000);
    const startedAt = Date.now();
    // `auth:refresh`: the round trip alone (not the lock wait, not the body read).
    // "ok" means the server ANSWERED, whatever the status — a 401 for a signed-out
    // visitor is a healthy answer and must not log as FAILED on every page load.
    const timing = startTiming("auth:refresh");
    let res: Response;
    try {
      res = await fetch(`${authBase}/auth/refresh`, {
        method: "POST",
        // Kept unconditional: web depends on it, and on desktop it is a harmless
        // no-op (the cookie exists in the jar, it just won't travel cross-site).
        credentials: "include",
        signal: controller.signal,
        ...(bodyToken
          ? {
              headers: { "content-type": "application/json" },
              body: JSON.stringify({ token: bodyToken }),
            }
          : {}),
      });
      timing(true);
    } catch (e) {
      timing(false);
      throw e;
    } finally {
      clearTimeout(timer);
    }
    // Return null on failure WITHOUT clearing the in-memory session. A failed
    // refresh is often transient — a rotating-refresh-token race, a reload firing
    // mid-refresh, or a brief network blip — and the current access token is
    // usually still valid. Nuking the session here turned every such blip into a
    // full logout + WS teardown + reconnect storm. The authoritative logout
    // decision lives at the call sites that know the context: SessionBootstrap
    // clears on a null result at page load (no token yet ⇒ go to /login), while
    // mid-session callers (the API 401-retry, the WS re-auth) just let the one
    // request fail and keep the session so the user isn't bounced on a hiccup.
    if (!res.ok) {
      let terminal = false;
      let code: string | undefined;
      // A 401 that names a terminal reason means the refresh family is gone:
      // no amount of retrying brings it back, and every later request will 401.
      // Clear the session so the router sends the user to /login instead of
      // leaving a signed-in-looking UI on top of a dead session.
      if (res.status === 401) {
        code = await res
          .json()
          .then((b: { code?: string }) => b?.code)
          .catch(() => undefined);
        if (code && TERMINAL_CODES.has(code)) {
          const hadActiveSession = useSession.getState().status === "authed";
          terminal = true;
          sessionDead = true;
          persist?.(null);
          useSession.getState().clear();
          // The store is cleared here on EVERY 401'd request that happens to
          // discover the session is dead (the API 401-retry, the WS re-auth,
          // the proactive refresh in runtime.tsx) — none of which are a user
          // action, so none of them had anywhere else to explain what just
          // happened. Fires exactly once per session-death: `sessionDead`
          // short-circuits every later call before it reaches here again.
          // Same wording as MfaChallenge.tsx's own "session expired" screen,
          // so the message is consistent regardless of which path found it —
          // reuses that screen's own catalog keys rather than duplicating them.
          if (hadActiveSession) {
            toast.error(i18n.t("auth:mfaChallenge.sessionExpired.title"), {
              description: i18n.t("auth:mfaChallenge.sessionExpired.subtitle"),
            });
          }
        }
      }
      // Which token source was presented, how long it took, and the server's
      // reason — enough to tell a spent token ('reused') from one the server has
      // never seen ('unknown'), a missing credential ('missing') and an edge
      // failure (5xx) apart from the console alone. Never the token itself.
      logger.warn(
        `[auth] refresh rejected status=${res.status} code=${code ?? "none"} source=${bodyToken ? "body" : "cookie"} ms=${Date.now() - startedAt} terminal=${terminal}`,
      );
        // 503 is the one 5xx that provably rotated nothing (see RefreshOutcome); every
      // other 5xx may have come from a gateway AFTER the rotation committed.
      return done(
        null,
        terminal ? "terminal" : res.status === 503 ? "unavailable" : res.status >= 500 ? "ambiguous" : "rejected",
      );
    }
    // Validate the session payload at the trust boundary rather than trusting a
    // bare cast — a malformed body fails the refresh cleanly (→ login) instead of
    // writing corrupt user/token state into the session store.
    // (A 200 with an unreadable body is AMBIGUOUS: the server processed it, so a
    // rotated token exists that this client never saw.)
    const parsed = SessionDTO.safeParse(await res.json());
    if (!parsed.success) return done(null, "ambiguous");
    const s = parsed.data;
    // The session store moved while this request was on the wire (sign-out,
    // or a sign-in as someone else) — this result is for a session that no
    // longer applies. Answer null rather than writing it in: a caller in the
    // middle of signing out must not watch the UI flip back to signed-in a
    // moment later, and a caller mid-login must not have their new session
    // overwritten by a rotation that started before it.
    if (epoch !== startEpoch) return done(null, "superseded");
    useSession.getState().setSession({ user: s.user, accessToken: s.accessToken, expiresIn: s.expiresIn });
    persist?.(s.accessToken);
    // Tell sibling tabs so they adopt this session instead of rotating again.
    broadcastSession(s);
    return done(s, "ok");
  } catch {
    // fetch rejected, our 30 s abort fired, or the 200 body would not parse.
    return done(null, "ambiguous");
  }
}

/**
 * After a refresh that FAILED without ending the session (the server refused it,
 * or the answer never arrived), every request in the same burst used to start its
 * own refresh: one pre-flight attempt, then one more per 401 it caused. A burst of
 * eight requests after a wake-up was up to sixteen /auth/refresh calls, each a
 * console error, and — because an unanswered rotation may have committed — each
 * an extra chance to replay a spent token. So a failure is remembered briefly and
 * answered locally. Any session-store change (sign-in, sign-out, a sibling tab's
 * session) invalidates it via `epoch`, and a success clears it.
 */
const FAILURE_COOLDOWN_MS = 3_000;
/** An outage backs off: 3 s, 6 s, 12 s, … capped, so a service that is down is
 *  asked less and less often instead of once per burst forever. */
const UNAVAILABLE_COOLDOWN_MAX_MS = 30_000;
/** Automatic recovery probes per outage episode. Past this the app waits for a
 *  request-driven refresh (itself paced by the cooldown) or the user's Retry. */
const MAX_AUTO_PROBES = 3;
let lastFailure: { at: number; epoch: number; result: RefreshResult; cooldownMs: number } | null = null;
let unavailableStreak = 0;
let probeTimer: ReturnType<typeof setTimeout> | null = null;

const cooldownAfter = (outcome: RefreshOutcome): number =>
  outcome === "unavailable"
    ? Math.min(FAILURE_COOLDOWN_MS * 2 ** Math.max(0, unavailableStreak - 1), UNAVAILABLE_COOLDOWN_MAX_MS)
    : FAILURE_COOLDOWN_MS;

/**
 * Forget the failure cooldown and the outage backoff. For a retry somebody
 * DECIDED on (the bootstrap's bounded retry, the "Retry now" button) — never for
 * a request that merely happens to need a token.
 */
export function resetRefreshCooldown(): void {
  lastFailure = null;
  unavailableStreak = 0;
  if (probeTimer) clearTimeout(probeTimer);
  probeTimer = null;
}

export function refreshSessionDetailed(
  authBase: string,
  persist?: (token: string | null) => void,
  getRefreshToken?: () => Promise<string | null>,
): Promise<RefreshResult> {
  // Circuit breaker: the family is revoked, so asking again can only produce
  // another 401. Answer locally until the user signs in again.
  if (sessionDead) return Promise.resolve(done(null, "terminal"));
  // Definitely offline: the request could only fail, and every failed fetch is
  // logged to the console once per attempt. Same answer, no request — which is
  // also what makes "offline" the one outcome where trying again is provably safe.
  if (isOffline()) return Promise.resolve(done(null, "offline"));
  if (inFlight) return inFlight;
  if (lastFailure && lastFailure.epoch === epoch && Date.now() - lastFailure.at < lastFailure.cooldownMs) {
    return Promise.resolve(lastFailure.result);
  }
  inFlight = (async () => {
    setRefreshing(true);
    try {
      const locks = (
        globalThis as unknown as {
          navigator?: {
            locks?: { request: <T>(name: string, cb: () => Promise<T>) => Promise<T> };
          };
        }
      ).navigator?.locks;
      const result = locks?.request
        ? // Exclusive lock across all same-origin tabs; held for the whole refresh.
          await locks.request("tb-auth-refresh", () => performRefresh(authBase, persist, getRefreshToken))
        : await performRefresh(authBase, persist, getRefreshToken);
      unavailableStreak = result.outcome === "unavailable" ? unavailableStreak + 1 : 0;
      lastFailure =
        result.outcome === "rejected" || result.outcome === "ambiguous" || result.outcome === "unavailable"
          ? { at: Date.now(), epoch, result, cooldownMs: cooldownAfter(result.outcome) }
          : null;
      // The 503 flag follows the latest answered refresh: set by a 503, cleared by
      // anything else the server said. A superseded result says nothing either way.
      if (result.outcome !== "superseded") setAuthUnavailable(result.outcome === "unavailable");
      if (result.outcome === "unavailable") scheduleProbe(authBase, persist, getRefreshToken);
      else if (probeTimer) {
        clearTimeout(probeTimer);
        probeTimer = null;
      }
      return result;
    } finally {
      // Release the in-flight slot the moment this refresh settles so the next
      // refresh (the following token expiry) starts fresh. Concurrent callers
      // during the request already share THIS promise via the guard above.
      inFlight = null;
      setRefreshing(false);
    }
  })();
  return inFlight;
}

/**
 * After a 503 on a refresh that happened while SIGNED IN, look again once the
 * backoff has elapsed — otherwise recovery waits for the next request that needs a
 * token (up to a minute on a healthy token), and the "temporarily unavailable"
 * notice outlives the outage. Bounded by MAX_AUTO_PROBES; the bootstrap, which has
 * no session yet, runs its own bounded retry instead.
 */
function scheduleProbe(
  authBase: string,
  persist?: (token: string | null) => void,
  getRefreshToken?: () => Promise<string | null>,
): void {
  if (probeTimer || unavailableStreak > MAX_AUTO_PROBES) return;
  if (useSession.getState().status !== "authed") return;
  probeTimer = setTimeout(() => {
    probeTimer = null;
    if (useSession.getState().status !== "authed") return;
    void refreshSessionDetailed(authBase, persist, getRefreshToken);
  }, cooldownAfter("unavailable") + 250);
}

/** The session, or null. Callers that only need that (the API client's 401 replay,
 *  the WS re-auth, the proactive timer) use this; the app's bootstrap, which must
 *  decide what to SHOW, uses {@link refreshSessionDetailed}. */
export function refreshSession(
  authBase: string,
  persist?: (token: string | null) => void,
  getRefreshToken?: () => Promise<string | null>,
): Promise<SessionDTO | null> {
  return refreshSessionDetailed(authBase, persist, getRefreshToken).then((r) => r.session);
}
