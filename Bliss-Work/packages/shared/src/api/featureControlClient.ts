/**
 * Remote configuration (feature flags, kill switches, version policy) — auth-svc `GET /config/client`.
 *
 * Returns the RAW JSON on purpose: the strict schema lives with the consumer (packages/app lib/featureControl), which
 * must be able to reject an invalid payload while keeping its previous valid one. Conditional retrieval: the previous
 * body's `etag` is sent as If-None-Match; a 304 comes back from CoreTransport as an ApiError(304) and is translated
 * here into `{ status: "not_modified" }`. Every other failure is thrown unchanged (ApiError carries status and
 * retryAfterMs, which the caller's back-off reads).
 */
import { z } from "zod";
import { ApiError, type ApiConfig, type CoreTransport } from "./core";

/** The configuration is a few KB. Anything near this bound is not a configuration. */
export const CLIENT_CONFIG_MAX_BYTES = 64 * 1024;

export type ClientConfigFetch = { status: "ok"; body: unknown } | { status: "not_modified" };

export interface ClientConfigRequest {
  platform: "desktop" | "web" | "mobile" | "android" | "ios";
  /** This build's NATIVE application version (desktop app.getVersion(); mobile versionName / CFBundleShortVersionString). */
  version: string | null;
  /** Mobile only: the Expo runtime version of the installed binary. Not an update id and not the app version. */
  runtime?: string | null;
  /** The highest configuration schema this client understands. */
  schema: number;
  /** `etag` of the configuration currently held, for If-None-Match. */
  etag: string | null;
}

export class FeatureControlClient {
  constructor(
    private readonly core: CoreTransport,
    private readonly cfg: ApiConfig,
  ) {}

  async clientConfig(req: ClientConfigRequest): Promise<ClientConfigFetch> {
    const q = new URLSearchParams({ platform: req.platform, schema: String(req.schema) });
    if (req.version) q.set("version", req.version);
    if (req.runtime) q.set("runtime", req.runtime);
    const headers: Record<string, string> = {};
    if (req.etag) headers["if-none-match"] = req.etag;
    try {
      const body = await this.core.req(
        this.cfg.authBase,
        `/config/client?${q.toString()}`,
        { method: "GET", headers },
        z.unknown(),
        { maxBytes: CLIENT_CONFIG_MAX_BYTES },
      );
      return { status: "ok", body };
    } catch (e) {
      if (e instanceof ApiError && e.status === 304) return { status: "not_modified" };
      throw e;
    }
  }
}
