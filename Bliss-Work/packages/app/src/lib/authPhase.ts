import { create } from "zustand";
import { useSession } from "../store/session";

/**
 * Where authentication stands, as ONE answer.
 *
 * The facts already existed — the session store knows signed-in/out, the refresh
 * module knows whether a refresh is on the wire or the auth service is not
 * answering, and the bootstrap knows whether the first answer is in — but each
 * lived in a different place, so each consumer re-derived "what is going on"
 * from a different subset and they disagreed (a 503 and a revoked session both
 * read as "not signed in"). This is the single derivation.
 *
 *   INITIALIZING             the first restore-from-cookie has not been decided yet.
 *   AUTHENTICATED            a live session, nothing in flight.
 *   REFRESHING               a live session whose token is being renewed. NOT a
 *                            logged-out state: the app keeps working on the old
 *                            token and the route does not change.
 *   UNAUTHENTICATED          decided: there is no session (no cookie, revoked,
 *                            expired, signed out). The ONLY phase that sends
 *                            anyone to the sign-in screen.
 *   TEMPORARILY_UNAVAILABLE  the auth service answered 503 to a refresh. Says
 *                            nothing about the session, so it never signs anyone
 *                            out and never redirects; it is shown as a recoverable
 *                            error and cleared by the next refresh that gets an
 *                            answer.
 *
 * 401 → UNAUTHENTICATED (or, with a non-terminal code, no change); 503 →
 * TEMPORARILY_UNAVAILABLE. They never share a path.
 */
export type AuthPhase =
  | "INITIALIZING"
  | "AUTHENTICATED"
  | "REFRESHING"
  | "UNAUTHENTICATED"
  | "TEMPORARILY_UNAVAILABLE";

interface Flags {
  /** SessionBootstrap has decided what to show (first refresh answered or given up on). */
  bootstrapped: boolean;
  /** A network refresh is in flight right now. */
  refreshing: boolean;
  /** The last refresh that got an answer got a 503. */
  unavailable: boolean;
}

export const useAuthFlags = create<Flags>(() => ({ bootstrapped: false, refreshing: false, unavailable: false }));

/** Pure: exported so the precedence can be tested without a store. */
export function deriveAuthPhase(status: "loading" | "authed" | "anon", flags: Flags): AuthPhase {
  if (flags.unavailable) return "TEMPORARILY_UNAVAILABLE";
  if (!flags.bootstrapped || status === "loading") return "INITIALIZING";
  if (status === "authed") return flags.refreshing ? "REFRESHING" : "AUTHENTICATED";
  return "UNAUTHENTICATED";
}

export function getAuthPhase(): AuthPhase {
  return deriveAuthPhase(useSession.getState().status, useAuthFlags.getState());
}

export function useAuthPhase(): AuthPhase {
  const status = useSession((s) => s.status);
  const flags = useAuthFlags();
  return deriveAuthPhase(status, flags);
}

export const markBootstrapped = (): void => useAuthFlags.setState({ bootstrapped: true });
export const setRefreshing = (refreshing: boolean): void => useAuthFlags.setState({ refreshing });
export const setAuthUnavailable = (unavailable: boolean): void => useAuthFlags.setState({ unavailable });

/** Test seam. */
export function resetAuthPhase(): void {
  useAuthFlags.setState({ bootstrapped: false, refreshing: false, unavailable: false });
}
