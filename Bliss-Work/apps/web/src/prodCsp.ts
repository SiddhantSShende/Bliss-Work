/**
 * Production Content-Security-Policy hygiene for the web shell.
 *
 * `index.html` carries a <meta> CSP that the Vite dev server needs to allow
 * `http://localhost:*` / `ws://localhost:*` (the services bind localhost in
 * dev). A PRODUCTION page served from https://<domain> has no reason to let
 * script-initiated requests reach a developer-style localhost port: every
 * production service base is origin-relative (`/api/...`, `/ws`) and therefore
 * same-origin. Leaving the dev origins in lets a script that gets past
 * `script-src` talk to whatever happens to listen on the visitor's loopback.
 *
 * So the production build removes ONLY loopback-origin sources from the meta
 * CSP. It never widens anything and never touches non-loopback sources
 * (`'self' https: wss:` and every other source are left exactly as written).
 *
 * The one exception: if the production build is explicitly configured to call
 * a loopback service (a local docker-compose stack baked with
 * `VITE_AUTH_BASE=http://localhost:8001`), stripping would break that stack,
 * so the policy is left alone and a warning is printed instead.
 *
 * Pure string functions only — no filesystem or Vite imports — so they are
 * unit-testable. Status of this change: SOURCE ONLY, tests NOT RUN.
 */

const LOOPBACK_HOSTS = new Set(["localhost", "127.0.0.1", "[::1]", "::1", "0.0.0.0"]);

/** `http://localhost:*`, `ws://127.0.0.1:8001`, `http://[::1]:*` … (scheme + loopback host, optional port). */
const LOOPBACK_SOURCE = /^(?:https?|wss?):\/\/(?:localhost|127\.0\.0\.1|\[::1\]|0\.0\.0\.0)(?::(?:\*|\d+))?(?:\/\S*)?$/i;

export function isLoopbackSource(token: string): boolean {
  return LOOPBACK_SOURCE.test(token);
}

/** Remove loopback-origin sources from one policy string. Directive names and every other source are preserved. */
export function stripLoopbackFromPolicy(policy: string): string {
  return policy
    .split(";")
    .map((directive) => {
      const tokens = directive.trim().split(/\s+/).filter(Boolean);
      return tokens.filter((t, i) => i === 0 || !isLoopbackSource(t)).join(" ");
    })
    .filter((d) => d.length > 0)
    .join("; ");
}

const META_TAG = /<meta\b[^>]*>/gi;
const IS_CSP_META = /http-equiv\s*=\s*["']Content-Security-Policy["']/i;
const CONTENT_ATTR = /(\bcontent\s*=\s*)(["'])([\s\S]*?)\2/i;

/** Apply `fn` to the policy inside every CSP <meta> tag (attribute order independent). */
function mapCspMetas(html: string, fn: (policy: string) => string): string {
  return html.replace(META_TAG, (tag) => {
    if (!IS_CSP_META.test(tag)) return tag;
    return tag.replace(CONTENT_ATTR, (_m, lead: string, quote: string, policy: string) => `${lead}${quote}${fn(policy)}${quote}`);
  });
}

export function stripLoopbackFromHtml(html: string): string {
  return mapCspMetas(html, stripLoopbackFromPolicy);
}

/** Loopback sources still present in any CSP <meta> of `html` (empty = clean). */
export function loopbackSourcesInHtml(html: string): string[] {
  const found: string[] = [];
  mapCspMetas(html, (policy) => {
    for (const t of policy.split(/[\s;]+/)) if (isLoopbackSource(t)) found.push(t);
    return policy;
  });
  return found;
}

/** True when any VITE_*_BASE / VITE_WS_URL is an absolute URL on a loopback host (relative values are never loopback). */
export function envTargetsLoopback(env: Record<string, string | undefined>): boolean {
  return Object.entries(env).some(([k, v]) => {
    if (!v || !/^VITE_.*(?:_BASE|_URL)$/.test(k)) return false;
    try {
      return LOOPBACK_HOSTS.has(new URL(v).hostname);
    } catch {
      return false; // "/api/auth" and other relative values are not absolute URLs
    }
  });
}
