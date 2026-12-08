/**
 * Desktop version verdict, computed LOCALLY from the policy values and this build's own version.
 *
 * Why local and not the server's `version.state`: the cached configuration outlives the build that fetched it. A
 * user who updates from 0.3.0 to 0.4.0 would otherwise see the cached "update required" until the next refresh.
 * The server computes the same verdict (services/auth-svc/app/feature_control/resolve.py:version_state); both are
 * tested against contracts/desktop-ota/version-policy.matrix.json.
 */

export type VersionState = "ok" | "update_available" | "update_required" | "unknown";

export interface VersionPolicy {
  recommended: string | null;
  minimum: string | null;
  enforcement: "notify" | "restrict";
  message: Record<string, string> | null;
  storeUrl: string | null;
  /** Mobile only: Expo runtime versions the operator accepts. null/absent = any. */
  supportedRuntimeVersions?: string[] | null;
}

const RUNTIME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/;
const VERSION_RE = /^(\d{1,6})\.(\d{1,6})\.(\d{1,6})(?:\.(\d{1,6}))?(?:[-+][0-9A-Za-z.+-]{0,40})?$/;

export type ParsedVersion = readonly [number, number, number, number];

export function parseVersion(value: unknown): ParsedVersion | null {
  if (typeof value !== "string") return null;
  const m = VERSION_RE.exec(value.trim());
  if (!m) return null;
  return [Number(m[1]), Number(m[2]), Number(m[3]), Number(m[4] ?? 0)];
}

export function compareVersions(a: ParsedVersion, b: ParsedVersion): number {
  for (let i = 0; i < 4; i++) {
    if (a[i]! !== b[i]!) return a[i]! < b[i]! ? -1 : 1;
  }
  return 0;
}

/**
 *  "unknown"          no/unparseable client version, or no policy knowledge — NEVER restricted (mass-lockout guard)
 *  "ok"               at or above recommended (or no policy)
 *  "update_available" below recommended, or below minimum while enforcement is 'notify'
 *  "update_required"  below minimum AND enforcement is 'restrict'
 */
export function versionState(policy: VersionPolicy | null, clientVersion: string | null, clientRuntime: string | null = null): VersionState {
  const client = parseVersion(clientVersion);
  if (!client) return "unknown";
  if (!policy) return "ok";
  const min = parseVersion(policy.minimum);
  const rec = parseVersion(policy.recommended);
  // Mobile: a binary whose Expo runtime is NOT on the allow-list is judged like one below the minimum. A runtime the
  // build did not report (or one outside the alphabet) is "not reported" and never restricts.
  const allowed = policy.supportedRuntimeVersions;
  const runtime = clientRuntime && RUNTIME_RE.test(clientRuntime.trim()) ? clientRuntime.trim() : null;
  const runtimeRejected = !!allowed && allowed.length > 0 && runtime !== null && !allowed.includes(runtime);
  if ((min && compareVersions(client, min) < 0) || runtimeRejected) return policy.enforcement === "restrict" ? "update_required" : "update_available";
  if (rec && compareVersions(client, rec) < 0) return "update_available";
  return "ok";
}
