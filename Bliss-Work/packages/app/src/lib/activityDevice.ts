/**
 * The id that tells the server which of one person's devices an activity
 * interval came from, so it can union intervals across devices without counting
 * the same wall-clock minute twice (telemetry-svc/app/reconcile.py).
 *
 * A random UUID minted once per install (desktop) or browser profile (web) and
 * kept in localStorage. Deliberately NOT derived from anything about the
 * hardware, the account or the network: it identifies a copy of the app, and
 * clearing site data makes a new one. Two tabs of one browser share it, which is
 * correct — they are one device.
 */
const KEY = "bw.activity.device.v1";
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

let memo: string | null = null;

export function getActivityDeviceId(): string {
  if (memo) return memo;
  try {
    const stored = globalThis.localStorage?.getItem(KEY);
    if (stored && UUID.test(stored)) return (memo = stored);
  } catch {
    /* storage unavailable (private mode, quota): fall through to a per-load id */
  }
  const fresh = crypto.randomUUID();
  try {
    globalThis.localStorage?.setItem(KEY, fresh);
  } catch {
    /* an id that lasts one page load still deduplicates within it */
  }
  return (memo = fresh);
}

/** Test seam: forget the cached id. */
export function resetActivityDeviceIdForTests(): void {
  memo = null;
}
