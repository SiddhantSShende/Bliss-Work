/**
 * Strict validation of the GET /config/client response (schemaVersion 1).
 *
 * Rejects the whole payload for: wrong schemaVersion, missing/extra properties, wrong types, malformed feature ids,
 * out-of-range numbers, non-https or non-allowlisted store links, text containing markup or control characters.
 * Accepts-and-ignores exactly ONE thing: a well-formed feature id this build does not know (a newer server). That is
 * the compatibility valve; it is counted and returned so the caller can log it.
 *
 * Nothing in a validated payload is ever evaluated: strings are rendered as text, numbers drive timers, booleans
 * drive visibility. There is no code path from this module to eval/Function/innerHTML/script/style injection.
 */
import { z } from "zod";
import { type FeatureId, type WidgetId, WIDGET_IDS, isFeatureId, isWidgetId } from "./catalogue";
import { parseVersion, type VersionPolicy } from "./version";

export const SCHEMA_VERSION = 1;
export const MAX_PAYLOAD_BYTES = 64 * 1024;

const FEATURE_ID_RE = /^[a-z][a-z0-9_]{0,24}(\.[a-z][a-z0-9_]{0,24}){1,3}$/;
const LOCALE_RE = /^[a-z]{2,3}(-[A-Za-z0-9]{2,8})?$/;
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/;
export type ClientPlatform = "desktop" | "android" | "ios";

/** Where a "get the new build" link may point, per platform. Mirrors services/auth-svc schema._STORE_HOSTS_BY_PLATFORM. */
const STORE_HOSTS: Record<ClientPlatform, ReadonlySet<string>> = {
  desktop: new Set(["apps.microsoft.com", "www.microsoft.com", "microsoft.com"]),
  android: new Set(["play.google.com"]),
  ios: new Set(["apps.apple.com", "itunes.apple.com"]),
};
const RUNTIME_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,39}$/;

export const TTL_MIN = 300;
export const TTL_MAX = 86_400;
export const MAX_STALE_MIN = 3_600;
export const MAX_STALE_MAX = 2_592_000;

const localizedText = z
  .record(z.string().regex(LOCALE_RE), z.string().min(1).max(280))
  .refine((m) => "en" in m, "text requires an 'en' entry")
  .refine((m) => Object.keys(m).length <= 12, "too many locales")
  .refine((m) => Object.values(m).every((v) => !CONTROL_RE.test(v) && !v.includes("<") && !v.includes(">")), "plain text only");

const versionString = z.string().refine((v) => parseVersion(v) !== null, "not a version");

const storeUrl = (platform: ClientPlatform) =>
  z
    .string()
    .max(200)
    .refine((v) => {
      try {
        const u = new URL(v);
        return u.protocol === "https:" && STORE_HOSTS[platform].has(u.hostname) && !u.username && !u.password && !u.port;
      } catch {
        return false;
      }
    }, "not an allowed store link");

const noticeSchema = z
  .object({
    id: z.string().regex(/^[a-z0-9][a-z0-9_-]{0,39}$/),
    severity: z.enum(["info", "warning"]),
    text: localizedText,
    expiresAt: z.string().max(40).optional(),
  })
  .strict();

const versionBlock = (platform: ClientPlatform) =>
  z
    .object({
      state: z.enum(["ok", "update_available", "update_required", "unknown"]),
      recommended: versionString.nullable(),
      minimum: versionString.nullable(),
      enforcement: z.enum(["notify", "restrict"]),
      message: localizedText.nullable(),
      storeUrl: storeUrl(platform).nullable(),
      // Mobile only (the server sends them only to android/ios).
      supportedRuntimeVersions: z.array(z.string().regex(RUNTIME_RE)).min(1).max(20).nullable().optional(),
      runtimeSupported: z.boolean().nullable().optional(),
    })
    .strict();

const responseSchema = (platform: ClientPlatform) =>
  z
  .object({
    schemaVersion: z.literal(SCHEMA_VERSION),
    configVersion: z.number().int().min(0).max(Number.MAX_SAFE_INTEGER),
    sources: z.object({ global: z.number().int().min(0), organization: z.number().int().min(0) }).strict(),
    updatedAt: z.string().max(40).nullable(),
    ttlSeconds: z.number().int().min(TTL_MIN).max(TTL_MAX),
    maxStaleSeconds: z.number().int().min(MAX_STALE_MIN).max(MAX_STALE_MAX),
    features: z.record(z.string().regex(FEATURE_ID_RE), z.boolean()),
    killSwitches: z.array(z.string().regex(FEATURE_ID_RE)).max(200),
    ui: z
      .object({
        dashboardWidgets: z
          .object({
            order: z.array(z.string().regex(/^[A-Za-z][A-Za-z0-9]{0,40}$/)).max(64),
            hidden: z.array(z.string().regex(/^[A-Za-z][A-Za-z0-9]{0,40}$/)).max(64),
          })
          .strict(),
        notice: noticeSchema.nullable(),
      })
      .strict(),
    version: versionBlock(platform).nullable(),
    // Mobile bodies echo their platform; the desktop body has never carried the key. A payload for ANOTHER platform
    // (a desktop cache read by mobile, an android body shown to ios) is refused, so a wrong-platform answer can never
    // be applied.
    platform: z.enum(["android", "ios"]).optional(),
    etag: z.string().regex(/^[\x21-\x7e]{1,80}$/),
  })
  .strict()
  .refine((r) => r.maxStaleSeconds >= r.ttlSeconds, "maxStaleSeconds < ttlSeconds")
  .refine((r) => (platform === "desktop" ? r.platform === undefined : r.platform === platform), "wrong platform")
  .refine(
    (r) => platform !== "desktop" || !r.version || (r.version.supportedRuntimeVersions === undefined && r.version.runtimeSupported === undefined),
    "mobile-only fields on a desktop payload",
  );

export interface ClientConfigNotice {
  id: string;
  severity: "info" | "warning";
  text: Record<string, string>;
  expiresAt: string | null;
}

export interface ClientConfig {
  configVersion: number;
  sources: { global: number; organization: number };
  updatedAt: string | null;
  ttlSeconds: number;
  maxStaleSeconds: number;
  /** Only ids this build knows. */
  features: Partial<Record<FeatureId, boolean>>;
  killSwitches: FeatureId[];
  dashboard: { order: WidgetId[]; hidden: WidgetId[] };
  notice: ClientConfigNotice | null;
  /** Policy values only — the verdict is computed locally against this build's version (version.ts). */
  versionPolicy: VersionPolicy | null;
  platform: ClientPlatform;
  etag: string;
}

export type ParseResult =
  | { ok: true; config: ClientConfig; ignoredFeatureIds: number }
  | { ok: false; reason: string };

export function parseClientConfig(raw: unknown, platform: ClientPlatform = "desktop"): ParseResult {
  const parsed = responseSchema(platform).safeParse(raw);
  if (!parsed.success) {
    // Paths only — never the offending value.
    const first = parsed.error.issues[0];
    return { ok: false, reason: `invalid configuration at ${first ? first.path.join(".") || "(root)" : "(root)"}` };
  }
  const r = parsed.data;
  const features: Partial<Record<FeatureId, boolean>> = {};
  let ignored = 0;
  for (const [id, value] of Object.entries(r.features)) {
    if (isFeatureId(id)) features[id] = value;
    else ignored++;
  }
  const kills = r.killSwitches.filter(isFeatureId);
  const known = (ids: string[]) => ids.filter((w): w is WidgetId => isWidgetId(w));
  const order = known(r.ui.dashboardWidgets.order);
  const config: ClientConfig = {
    configVersion: r.configVersion,
    sources: r.sources,
    updatedAt: r.updatedAt,
    ttlSeconds: r.ttlSeconds,
    maxStaleSeconds: r.maxStaleSeconds,
    features,
    killSwitches: kills,
    dashboard: {
      order: [...order, ...WIDGET_IDS.filter((w) => !order.includes(w))],
      hidden: known(r.ui.dashboardWidgets.hidden),
    },
    notice: r.ui.notice ? { ...r.ui.notice, expiresAt: r.ui.notice.expiresAt ?? null } : null,
    versionPolicy: r.version
      ? {
          recommended: r.version.recommended,
          minimum: r.version.minimum,
          enforcement: r.version.enforcement,
          message: r.version.message,
          storeUrl: r.version.storeUrl,
          supportedRuntimeVersions: r.version.supportedRuntimeVersions ?? null,
        }
      : null,
    platform,
    etag: r.etag,
  };
  return { ok: true, config, ignoredFeatureIds: ignored };
}
