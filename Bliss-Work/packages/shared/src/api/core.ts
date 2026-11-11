/**
 * Shared transport for the typed REST client (see client.ts): request
 * dispatch, auth-retry, response-size bounding, and error normalization.
 * Extracted from ApiClient (ARCH-01 remediation) — every domain client
 * (BillingClient, StickyClient, ...) and ApiClient itself hold one
 * CoreTransport instance rather than inheriting from a shared base class.
 */
import { z } from "zod";
import { logger } from "../logging";
import { ApiErrorBody, ErrorCode, httpStatusToCode } from "../types/errors";

export interface ApiConfig {
  authBase: string; // e.g. http://localhost:8001
  taskBase: string; // e.g. http://localhost:8002
  messagingBase: string; // e.g. http://localhost:8004
  telemetryBase: string; // member activity record, e.g. http://localhost:8006
  notificationBase: string; // notifications are served by task/notification svc
  presenceBase: string; // ws-gateway HTTP, e.g. http://localhost:8090
  /**
   * integrations-svc — connected-account OAuth (Settings > Microsoft 365).
   *
   * OPTIONAL, same reasoning as stickyBase/graphBase below: mobile has no
   * Settings surface for this yet, so its platform config simply omits it.
   * Every method that needs it treats an absent base as "feature
   * unavailable on this platform" rather than throwing.
   */
  integrationsBase?: string;
  /**
   * sticky-svc — desktop sticky-note task pins. OPTIONAL: mobile has no
   * sticky-note surface, so its platform config simply omits it. Every
   * sticky method treats an absent base as "feature unavailable on this
   * platform" (see StickyClient).
   */
  stickyBase?: string;
  /**
   * graph-gw — read-composition GraphQL gateway. OPTIONAL, same reasoning
   * as stickyBase above.
   */
  graphBase?: string;
  /**
   * billing-svc — org credit balance/ledger/catalog. OPTIONAL, same
   * posture as stickyBase/integrationsBase: every billing method below
   * rejects (rather than silently no-ops) when it is absent.
   */
  billingBase?: string;
  getToken: () => string | null | Promise<string | null>;
  /**
   * Mint a fresh access token when an authed request 401s (the short-lived
   * access token expired). Returns the new token, or null if refresh failed.
   * Called at most once per request, then the request is retried. MUST be
   * single-flight (the refresh token rotates; concurrent refreshes revoke the
   * session) — callers wire this to the shared `refreshSession`.
   */
  refreshToken?: () => Promise<string | null>;
  /** Abort an in-flight request after this many ms (default 30000) so a stalled
   *  connection can't pin a request — and the UI state waiting on it — open
   *  forever. Each attempt (including the post-refresh retry) gets a fresh timer. */
  timeoutMs?: number;
  /**
   * Which process constructed this client ("web", "electron", "electron-utility",
   * …) — surfaced only in the temporary authDiag log below, to tell apart the
   * renderer's own ApiClient from the Electron utility process's separate one
   * (apps/desktop/src/main/ws-process.ts) when correlating a failing request.
   * Omit outside that investigation; it has no effect on requests themselves.
   */
  clientId?: string;
}

/**
 * Ids get spliced straight into request paths (`/auth/members/${userId}`,
 * `/api/v1/calls/${callId}`, ...). A crafted id containing a dot-segment —
 * raw, percent-encoded, or backslash-separated (http(s) URL parsing treats a
 * backslash as "/") — must not be able to redirect the request to a
 * different endpoint on the same origin. `req()` checks every outgoing path
 * here rather than trusting each of the ~100 id-interpolated methods above
 * to sanitize its own argument.
 *
 * Only the path portion (before `?`/`#`) is checked, and only whole segments
 * are rejected — a legitimate id containing dots (`a..b`) or a query string
 * with dots is untouched.
 */
export function assertSafeRequestPath(path: string): void {
  const pathname = path.split(/[?#]/, 1)[0] ?? path;
  for (const segment of pathname.split(/[/\\]/)) {
    if (segment === "") continue;
    let decoded: string;
    try {
      decoded = decodeURIComponent(segment);
    } catch {
      // Malformed percent-encoding is itself untrusted-looking input.
      throw new ApiError(400, "invalid request path segment");
    }
    if (decoded === "." || decoded === "..") {
      throw new ApiError(400, "invalid request path segment");
    }
  }
}

export interface JsonResponseLimits {
  readonly maxBytes?: number;
  readonly array?: { readonly path: readonly string[]; readonly maxItems: number };
  readonly nestedArrays?: readonly { readonly path: readonly string[]; readonly maxItems: number }[];
}

export async function readBoundedJson(res: Response, maxBytes: number): Promise<unknown> {
  const contentLength = Number(res.headers.get("content-length"));
  if (Number.isFinite(contentLength) && contentLength > maxBytes) {
    await res.body?.cancel();
    throw new ApiError(502, "response exceeded configured size limit", { local: true });
  }

  const reader = res.body?.getReader();
  if (!reader) return res.json();

  const chunks: Uint8Array[] = [];
  let byteLength = 0;
  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      byteLength += value.byteLength;
      if (byteLength > maxBytes) {
        await reader.cancel();
        throw new ApiError(502, "response exceeded configured size limit", { local: true });
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(byteLength);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
}

export function enforceArrayLimit(value: unknown, path: readonly string[], maxItems: number): void {
  let targets = [value];
  for (const key of path) {
    const next: unknown[] = [];
    for (const target of targets) {
      if (!target || typeof target !== "object") continue;
      if (key === "*") {
        if (Array.isArray(target)) {
          for (const item of target) next.push(item);
        }
      } else {
        next.push((target as Record<string, unknown>)[key]);
      }
    }
    targets = next;
  }
  for (const target of targets) {
    if (Array.isArray(target) && target.length > maxItems) {
      throw new ApiError(502, "response exceeded configured collection limit", { local: true });
    }
  }
}

/** The gateway echoes the platform's own ErrorCode vocabulary in
 *  `extensions.code`. Anything else is treated as absent rather than trusted —
 *  the UI switches on these values. Exported (not re-exported from client.ts)
 *  purely so ApiClient.graphql() — which stays in client.ts — can keep using
 *  it; it is not part of this package's public barrel. */
export function asErrorCode(code: string | undefined): ErrorCode | undefined {
  const known: ErrorCode[] = [
    "bad_request",
    "unauthorized",
    "forbidden",
    "not_found",
    "conflict",
    "call_session_active",
    "call_ended",
    "validation_error",
    "rate_limited",
    "internal_error",
    "service_unavailable",
    "gateway_timeout",
  ];
  return known.find((c) => c === code);
}

export class ApiError extends Error {
  public readonly code: ErrorCode;
  /** A service's own machine-readable code when it is outside the platform
   *  `ErrorCode` vocabulary (e.g. auth-svc's OWNER_TRANSFER_REQUIRED). `code`
   *  then falls back to the HTTP-status default. */
  public readonly domainCode?: string;
  public readonly requestId: string;
  public readonly details?: Record<string, unknown>;
  /**
   * Raised by THIS client, not by the server: a response that failed local
   * validation or a size/collection bound. The status (502) only says "the reply
   * was unusable"; asking again returns the same reply, so retry policy must not
   * treat it as a transient gateway error.
   */
  public readonly local: boolean;
  /** The server's `Retry-After`, in milliseconds, when it sent a usable one. */
  public readonly retryAfterMs?: number;
  /**
   * THIS client gave up waiting (its own abort timer), as opposed to a 408 the
   * server sent. The status is 408 either way; only this flag says no response
   * ever arrived, which is what makes it a symptom of a slow or silent server
   * rather than a verdict from one.
   */
  public readonly clientTimeout: boolean;

  constructor(
    public readonly status: number,
    message: string,
    opts: {
      code?: ErrorCode;
      domainCode?: string;
      requestId?: string;
      details?: Record<string, unknown>;
      local?: boolean;
      retryAfterMs?: number;
      clientTimeout?: boolean;
    } = {},
  ) {
    super(message);
    this.name = "ApiError";
    this.code = opts.code ?? httpStatusToCode(status);
    this.domainCode = opts.domainCode;
    this.requestId = opts.requestId ?? "";
    this.details = opts.details;
    this.local = opts.local ?? false;
    this.retryAfterMs = opts.retryAfterMs;
    this.clientTimeout = opts.clientTimeout ?? false;
  }

  static async fromResponse(res: Response): Promise<ApiError> {
    const requestId = res.headers.get("x-request-id") ?? "";
    const retryAfterMs = parseRetryAfter(res.headers.get("retry-after"));
    const text = await res.text().catch(() => "");
    if (!text) {
      return new ApiError(res.status, res.statusText || "request failed", { requestId, retryAfterMs });
    }
    try {
      const body = JSON.parse(text) as Partial<ApiErrorBody>;
      const err = body.error;
      if (err && typeof err === "object") {
        return new ApiError(res.status, err.message ?? res.statusText, {
          code: asErrorCode(err.code),
          domainCode: asErrorCode(err.code) === undefined && typeof err.code === "string" ? err.code : undefined,
          requestId: err.requestId || requestId,
          details: err.details,
          retryAfterMs,
        });
      }
    } catch {
      // body wasn't JSON — fall through with the raw text
    }
    return new ApiError(res.status, text, { requestId, retryAfterMs });
  }
}

/** `Retry-After` is either delta-seconds or an HTTP date. Anything else, or a
 *  negative/NaN result, is "no usable hint". */
export function parseRetryAfter(value: string | null, now: number = Date.now()): number | undefined {
  if (!value) return undefined;
  const trimmed = value.trim();
  const ms = /^\d+$/.test(trimmed) ? Number(trimmed) * 1000 : Date.parse(trimmed) - now;
  return Number.isFinite(ms) && ms >= 0 ? ms : undefined;
}

/**
 * The shared request/response pipeline every domain client (and ApiClient
 * itself, for the methods not yet extracted) calls through. One instance per
 * ApiClient, injected into each domain client's constructor — composition,
 * not inheritance, so each domain class's only dependency is explicit.
 */
export class CoreTransport {
  constructor(private readonly cfg: ApiConfig) {}

  async req<T>(
    base: string,
    path: string,
    init: RequestInit = {},
    // Bind T to the schema's OUTPUT type. Pinning the Input param to `unknown`
    // (rather than the bare `z.ZodType<T>`) is what makes inference pick the
    // output side for schemas carrying `.default()` (e.g. ChannelDTO's
    // isLocked/iAmMember) — otherwise T would resolve to the looser input type
    // where those fields are optional, leaking `boolean | undefined` downstream.
    schema?: z.ZodType<T, unknown>,
    responseLimits?: JsonResponseLimits,
    retried = false,
  ): Promise<T> {
    assertSafeRequestPath(path);
    const token = await this.cfg.getToken();
    const headers: Record<string, string> = {
      "content-type": "application/json",
      ...(init.headers as Record<string, string>),
    };
    if (token) headers["authorization"] = `Bearer ${token}`;

    // Preserve the support-correlation id across auth retries without logging
    // request metadata or payloads in the browser console.
    const requestId =
      (init.headers as Record<string, string> | undefined)?.["x-request-id"] ??
      (typeof crypto !== "undefined" && "randomUUID" in crypto ? crypto.randomUUID() : `${Date.now()}-${Math.random()}`);
    headers["x-request-id"] = requestId;

    // Abort a hung request after timeoutMs (default 30s). Without this a stalled
    // TCP connection, OR a response whose headers arrive but whose body then
    // stalls (res.json() never settles), blocks the promise — and any UI
    // waiting on it — indefinitely. The timer stays armed across the body
    // read too, not just the initial fetch() call, and is cleared only once
    // in one `finally` covering the whole attempt.
    const controller = new AbortController();
    const timeoutMs = this.cfg.timeoutMs ?? 30_000;
    const timer = setTimeout(() => controller.abort(), timeoutMs);
    try {
      let res: Response;
      try {
        res = await fetch(`${base}${path}`, {
          ...init,
          headers,
          credentials: "include",
          signal: controller.signal,
        });
      } catch (e) {
        if (e instanceof DOMException && e.name === "AbortError") {
          throw new ApiError(408, `request timed out after ${timeoutMs}ms`, { clientTimeout: true });
        }
        throw e; // network / DNS failure — surface as-is
      }
      // Access tokens expire after ~15 min. When an AUTHED request 401s, silently
      // refresh once and retry so an expired token self-heals instead of
      // cascading 401s across every screen. Guard on `token` so a genuinely
      // unauthenticated 401 (e.g. a bad login) stays a real error, and on
      // `retried` so a still-401 after refresh fails out instead of looping.
      // The retry re-reads getToken(), which now returns the refreshed token.
      // NOTE: this fires once per 401'd request, and the presence poll alone runs
      // every 20s on three screens. When the refresh token itself is dead that
      // adds up to an endless drip of doomed refreshes, so `refreshSession` keeps
      // a circuit breaker (see packages/app/src/lib/refresh.ts) and answers null
      // locally once the session is terminal. Retrying here stays correct.
      if (res.status === 401 && token && !retried && this.cfg.refreshToken) {
        const fresh = await this.cfg.refreshToken();
        if (fresh) {
          // Carry the same support-correlation id into the retry.
          const retryInit = { ...init, headers: { ...(init.headers as Record<string, string>), "x-request-id": requestId } };
          return await this.req<T>(base, path, retryInit, schema, responseLimits, true);
        }
      }
      if (!res.ok) {
        throw await ApiError.fromResponse(res);
      }
      if (res.status === 204) return undefined as T;
      if (schema) {
        const body =
          responseLimits?.maxBytes !== undefined
            ? await readBoundedJson(res, responseLimits.maxBytes)
            : await res.json();
        if (responseLimits?.array) {
          enforceArrayLimit(body, responseLimits.array.path, responseLimits.array.maxItems);
        }
        for (const limit of responseLimits?.nestedArrays ?? []) {
          enforceArrayLimit(body, limit.path, limit.maxItems);
        }
        const parsed = schema.safeParse(body);
        if (!parsed.success) {
          logger.warn("response validation failed", { issueCount: parsed.error.issues.length });
          throw new ApiError(502, "invalid response from server", { code: undefined, local: true });
        }
        return parsed.data;
      }
      return (await res.json()) as T;
    } catch (e) {
      if (e instanceof DOMException && e.name === "AbortError") {
        throw new ApiError(408, `request timed out after ${timeoutMs}ms`, { clientTimeout: true });
      }
      throw e;
    } finally {
      clearTimeout(timer);
    }
  }
}
