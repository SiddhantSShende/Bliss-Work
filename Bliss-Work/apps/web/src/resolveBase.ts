// Domain-agnostic service URLs for the web bundle.
//
// A VITE_* base that starts with a single "/" ("/api/auth", "/ws") is resolved
// against the page's own origin when the app starts, so ONE built bundle (and
// therefore one web image) serves every domain that fronts the stack. Absolute
// values ("https://api.example.com/auth") pass through untouched, which keeps
// dev (`http://localhost:8001`) and any split-host deployment working.
//
// Everything downstream (`new URL(...)`, the `ws`→`http` presence derivation in
// packages/app/src/lib/runtime.tsx) only ever sees the resolved absolute URL.

type HttpLocation = Pick<Location, "origin">;
type WsLocation = Pick<Location, "protocol" | "host">;

/** True for an origin-relative path; "//host/x" is protocol-relative, not ours. */
function isOriginRelative(value: string): boolean {
  return value.startsWith("/") && !value.startsWith("//");
}

export function resolveHttpBase(
  value: string | undefined,
  loc: HttpLocation,
): string | undefined {
  if (value === undefined || !isOriginRelative(value)) return value;
  return `${loc.origin}${value.replace(/\/+$/, "")}`;
}

export function resolveWsUrl(value: string | undefined, loc: WsLocation): string | undefined {
  if (value === undefined || !isOriginRelative(value)) return value;
  const scheme = loc.protocol === "https:" ? "wss:" : "ws:";
  return `${scheme}//${loc.host}${value}`;
}
