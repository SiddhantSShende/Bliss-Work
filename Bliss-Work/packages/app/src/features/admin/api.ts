/**
 * Typed-ish client for `/admin/v1`.
 *
 * Deliberately separate from the normal `ApiClient`: that client is wired to
 * the org session's access token and refreshes it on 401. The Super Admin has
 * a different credential and no refresh token, so reusing it would be wrong in
 * both directions. This client sends one token, never retries auth, and reports
 * a 401 to the shell so it can return to `/admin/login`.
 */

export type QueryValues = Record<string, string | number | boolean | null | undefined>;

export class AdminApiError extends Error {
  readonly status: number;
  readonly body: unknown;

  constructor(status: number, message: string, body?: unknown) {
    super(message);
    this.name = "AdminApiError";
    this.status = status;
    this.body = body;
  }
}

const DEFAULT_TIMEOUT_MS = 20_000;

function buildUrl(base: string, path: string, params?: QueryValues): string {
  // `base` may be a relative path (e.g. "/_svc/auth", the dev-only same-origin
  // proxy prefix) rather than an absolute origin, and `new URL()` throws for a
  // relative string unless a base to resolve it against is also supplied.
  const url = new URL(`${base.replace(/\/$/, "")}/admin/v1${path}`, window.location.origin);
  for (const [key, value] of Object.entries(params ?? {})) {
    if (value === undefined || value === null || value === "") continue;
    url.searchParams.set(key, String(value));
  }
  return url.toString();
}

function errorMessage(body: unknown, fallback: string): string {
  if (typeof body === "object" && body !== null) {
    const record = body as Record<string, unknown>;
    const detail = record.detail;
    if (typeof detail === "string" && detail.trim()) return detail;
    const error = record.error;
    if (typeof error === "object" && error !== null) {
      const message = (error as Record<string, unknown>).message;
      if (typeof message === "string" && message.trim()) return message;
    }
    const message = record.message;
    if (typeof message === "string" && message.trim()) return message;
  }
  return fallback;
}

async function fetchWithDeadline(
  url: string,
  init: RequestInit,
  timeoutMs = DEFAULT_TIMEOUT_MS,
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetch(url, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

export class AdminApi {
  private readonly base: string;
  private readonly token: string;
  private readonly onUnauthorized: () => void;

  constructor(authBase: string, token: string, onUnauthorized: () => void) {
    this.base = authBase;
    this.token = token;
    this.onUnauthorized = onUnauthorized;
  }

  private async request(
    method: "GET" | "POST" | "PATCH",
    path: string,
    options: { params?: QueryValues; body?: unknown } = {},
  ): Promise<unknown> {
    let response: Response;
    try {
      response = await fetchWithDeadline(buildUrl(this.base, path, options.params), {
        method,
        headers: {
          Authorization: `Bearer ${this.token}`,
          ...(options.body === undefined ? {} : { "Content-Type": "application/json" }),
        },
        body: options.body === undefined ? undefined : JSON.stringify(options.body),
        cache: "no-store",
      });
    } catch (err) {
      const timedOut = err instanceof DOMException && err.name === "AbortError";
      throw new AdminApiError(
        0,
        timedOut
          ? "The admin service did not respond in time."
          : "Unable to reach the admin service. Check your connection and try again.",
      );
    }

    if (response.status === 401 || response.status === 403) {
      this.onUnauthorized();
      throw new AdminApiError(response.status, "Your admin session has expired. Sign in again.");
    }

    const contentType = response.headers.get("content-type") ?? "";
    let parsed: unknown = null;
    if (contentType.includes("application/json")) {
      parsed = await response.json().catch(() => null);
    } else if (contentType.startsWith("text/")) {
      parsed = await response.text().catch(() => null);
    }

    if (!response.ok) {
      throw new AdminApiError(
        response.status,
        errorMessage(parsed, `The admin service returned HTTP ${response.status}.`),
        parsed,
      );
    }
    return parsed;
  }

  async get<T>(path: string, params?: QueryValues): Promise<T> {
    return (await this.request("GET", path, { params })) as T;
  }

  async post<T>(path: string, body?: unknown, params?: QueryValues): Promise<T> {
    return (await this.request("POST", path, { params, body })) as T;
  }

  async patch<T>(path: string, body?: unknown): Promise<T> {
    return (await this.request("PATCH", path, { body })) as T;
  }

  async download(path: string, params?: QueryValues): Promise<{ blob: Blob; filename: string }> {
    let response: Response;
    try {
      response = await fetchWithDeadline(buildUrl(this.base, path, params), {
        headers: { Authorization: `Bearer ${this.token}` },
        cache: "no-store",
      });
    } catch (err) {
      const timedOut = err instanceof DOMException && err.name === "AbortError";
      throw new AdminApiError(
        0,
        timedOut ? "The export timed out." : "Unable to reach the admin service.",
      );
    }
    if (response.status === 401 || response.status === 403) {
      this.onUnauthorized();
      throw new AdminApiError(response.status, "Your admin session has expired. Sign in again.");
    }
    if (!response.ok) {
      let body: unknown = null;
      try {
        body = await response.json();
      } catch {
        body = null;
      }
      throw new AdminApiError(
        response.status,
        errorMessage(body, `The export failed (HTTP ${response.status}).`),
        body,
      );
    }

    const disposition = response.headers.get("content-disposition") ?? "";
    const match = /filename="?([^";]+)"?/i.exec(disposition);
    return {
      blob: await response.blob(),
      filename: match?.[1] ?? "blisswork-export.csv",
    };
  }
}

export function saveDownload(blob: Blob, filename: string): void {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  document.body.appendChild(anchor);
  anchor.click();
  anchor.remove();
  // Revoke on the next macrotask so Safari has started the download.
  setTimeout(() => URL.revokeObjectURL(url), 0);
}
