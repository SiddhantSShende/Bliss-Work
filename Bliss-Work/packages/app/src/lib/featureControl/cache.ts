/**
 * Last-valid-configuration cache.
 *
 * LOCATION   renderer localStorage (the same store the app already uses for UI prefs — lib/localStore.ts). In the
 *            packaged desktop app that is the Electron profile's localStorage for the file:// renderer, under the user's
 *            OS account. It holds NO secrets: only the validated configuration (booleans, version numbers, short plain
 *            text). Tokens never pass through this module.
 * FORMAT     { v: 1, identity: "<userId>:<orgId>", fetchedAt: <ms epoch>, raw: <the server response, verbatim> }
 * VALIDATION `raw` is re-run through parseClientConfig on every load — the same strict schema as a network response —
 *            so a hand-edited, truncated or schema-incompatible entry is rejected exactly like a bad response.
 * EXPIRY     usable while now - fetchedAt <= config.maxStaleSeconds (server-supplied, clamped by the schema to
 *            1 h..30 d). Past that the entry is DELETED and the app falls back to catalogue defaults. A `fetchedAt` in
 *            the future (clock moved backwards / tampering) beyond a small skew allowance is treated as corrupt.
 * SCOPE      one entry, bound to one identity. A different user or organisation never reads it (and the load removes
 *            it), so tenant A's configuration cannot be shown to tenant B on a shared machine.
 */
import { MAX_PAYLOAD_BYTES, parseClientConfig, type ClientConfig, type ClientPlatform } from "./schema";

export const CACHE_KEY = "tb.featureControl.v1";
const CACHE_VERSION = 1;
const FUTURE_SKEW_MS = 5 * 60_000;

export interface KeyValueStore {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export type CacheLoad =
  | { kind: "hit"; config: ClientConfig; raw: unknown; fetchedAt: number }
  | { kind: "miss" }
  | { kind: "expired" }
  | { kind: "corrupt"; reason: string };

export function defaultStore(): KeyValueStore | null {
  try {
    return typeof localStorage === "undefined" ? null : localStorage;
  } catch {
    return null; // storage access can throw (privacy mode, locked-down contexts)
  }
}

export class ConfigCache {
  constructor(
    private readonly store: KeyValueStore | null = defaultStore(),
    private readonly platform: ClientPlatform = "desktop",
  ) {}

  load(identity: string, now: number): CacheLoad {
    if (!this.store) return { kind: "miss" };
    let text: string | null;
    try {
      text = this.store.getItem(CACHE_KEY);
    } catch {
      return { kind: "miss" };
    }
    if (text === null) return { kind: "miss" };
    if (text.length > MAX_PAYLOAD_BYTES * 2) return this.corrupt("oversized");
    let entry: unknown;
    try {
      entry = JSON.parse(text);
    } catch {
      return this.corrupt("not json");
    }
    if (typeof entry !== "object" || entry === null) return this.corrupt("not an object");
    const e = entry as Record<string, unknown>;
    if (e.v !== CACHE_VERSION) return this.corrupt("unknown cache version");
    if (typeof e.identity !== "string" || typeof e.fetchedAt !== "number" || !Number.isFinite(e.fetchedAt)) {
      return this.corrupt("bad envelope");
    }
    if (e.identity !== identity) {
      this.clear(); // someone else's: never show it, and don't keep it around
      return { kind: "miss" };
    }
    if (e.fetchedAt > now + FUTURE_SKEW_MS) return this.corrupt("fetchedAt in the future");
    const parsed = parseClientConfig(e.raw, this.platform);
    if (!parsed.ok) return this.corrupt(parsed.reason);
    if (now - e.fetchedAt > parsed.config.maxStaleSeconds * 1000) {
      this.clear();
      return { kind: "expired" };
    }
    return { kind: "hit", config: parsed.config, raw: e.raw, fetchedAt: e.fetchedAt };
  }

  save(identity: string, raw: unknown, fetchedAt: number): void {
    if (!this.store) return;
    try {
      this.store.setItem(CACHE_KEY, JSON.stringify({ v: CACHE_VERSION, identity, fetchedAt, raw }));
    } catch {
      /* quota / unavailable: the in-memory configuration still drives this session */
    }
  }

  clear(): void {
    try {
      this.store?.removeItem(CACHE_KEY);
    } catch {
      /* nothing to do */
    }
  }

  private corrupt(reason: string): CacheLoad {
    this.clear(); // a corrupt entry must not be re-read forever
    return { kind: "corrupt", reason };
  }
}
