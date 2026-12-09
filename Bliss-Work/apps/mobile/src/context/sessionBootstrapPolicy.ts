export function shouldRetrySessionBootstrap(session: unknown | null, sessionDead: boolean): boolean {
  return session === null && !sessionDead;
}

export function sessionBootstrapRetryDelay(attempt: number): number {
  return Math.min(1_000 * 2 ** Math.max(0, attempt - 1), 30_000);
}

/**
 * True when the server ANSWERED the bootstrap refresh and said "there is no session"
 * (no refresh token yet, or one it rejects), as opposed to a network/5xx blip where
 * the answer is unknown. Only then may the store leave its initial `loading` state:
 * without this a fresh install or a signed-out relaunch spun forever, because a
 * missing token is a non-terminal 401 that nothing else clears (web's
 * SessionBootstrap clears on the same outcomes). `superseded` means the user already
 * signed in or out while the request was in flight, so the store must be left alone.
 */
export function isDecidedNoSession(session: unknown | null, outcome: string): boolean {
  return session === null && (outcome === 'rejected' || outcome === 'terminal');
}
