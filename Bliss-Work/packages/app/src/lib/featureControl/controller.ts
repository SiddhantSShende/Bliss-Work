/**
 * The configuration state machine. Framework-free so every failure mode is unit-testable with fake timers and a fake
 * fetcher (controller.test.ts). The React layer (FeatureControlProvider) only wires deps in and renders `getState()`.
 *
 * FALLBACK POLICY (the documented behaviour — DESKTOP_OTA_IMPLEMENTATION.md §6 — implemented ONLY here and in
 * effective.ts):
 *
 *   startup, cache fresh        use the cache immediately; refresh in the background; never block the UI
 *   startup, cache stale        use the cache (still inside its hard expiry) while refreshing
 *   startup, no/expired/corrupt cache   catalogue defaults (failClosed features OFF) while the first fetch runs
 *   refresh OK (200)            replace config, save cache, next refresh in ttlSeconds (+/-10% jitter)
 *   refresh 304                 keep config, RENEW the cache timestamp (the server just re-confirmed it)
 *   refresh fails (offline, timeout, 5xx, 401/403, 429, invalid or unsupported response)
 *                               KEEP the last valid config, back off 30 s -> 15 min (honouring Retry-After)
 *   no successful contact for maxStaleSeconds   DROP the config: defaults apply (failClosed OFF), cache deleted
 *   identity change (user or org)               drop everything, load that identity's cache, fetch immediately
 *   sign-out                                    drop everything and delete the cache
 *
 * Never applied from a response that fails validation: the previous valid configuration stays in force.
 */
import { ConfigCache } from "./cache";
import { parseClientConfig, type ClientConfig, type ClientPlatform } from "./schema";

export type FetchOutcome = { status: "ok"; body: unknown } | { status: "not_modified" };
export type ConfigSource = "none" | "cache" | "network";

export interface ControllerState {
  identity: string | null;
  /** The configuration in force, or null when none is valid (defaults apply). */
  config: ClientConfig | null;
  source: ConfigSource;
  /** True from identity change until the first network answer when nothing usable was cached. */
  loading: boolean;
  /** ms epoch of the last successful server contact (200 or 304) for this identity. */
  lastCheckedAt: number | null;
  lastError: string | null;
  failures: number;
  /** Bumped whenever time alone changes the answer (config expiry, notice expiry) so subscribers re-render. */
  tick: number;
}

export interface ControllerDeps {
  fetchConfig(req: { etag: string | null }): Promise<FetchOutcome>;
  cache: ConfigCache;
  /** Which platform's payloads to accept. Default desktop (every existing caller). Must match the cache's platform. */
  platform?: ClientPlatform;
  now?: () => number;
  setTimer?: (fn: () => void, ms: number) => unknown;
  clearTimer?: (handle: unknown) => void;
  random?: () => number;
  log?: (event: string, data?: Record<string, unknown>) => void;
}

export const MIN_ATTEMPT_GAP_MS = 15_000;
export const BACKOFF_BASE_MS = 30_000;
export const BACKOFF_MAX_MS = 15 * 60_000;
const MAX_TIMER_MS = 6 * 60 * 60_000; // far below setTimeout's 2^31 cap, and re-checks expiry at least this often

const INITIAL: ControllerState = {
  identity: null,
  config: null,
  source: "none",
  loading: false,
  lastCheckedAt: null,
  lastError: null,
  failures: 0,
  tick: 0,
};

export class FeatureControlController {
  private state: ControllerState = INITIAL;
  private readonly listeners = new Set<() => void>();
  private raw: unknown = null;
  private generation = 0;
  private inflight: Promise<void> | null = null;
  private refreshTimer: unknown = null;
  private expiryTimer: unknown = null;
  private lastAttemptAt = 0;
  private disposed = false;

  private readonly now: () => number;
  private readonly setTimer: (fn: () => void, ms: number) => unknown;
  private readonly clearTimer: (h: unknown) => void;
  private readonly random: () => number;

  constructor(private readonly deps: ControllerDeps) {
    this.now = deps.now ?? Date.now;
    this.setTimer = deps.setTimer ?? ((fn, ms) => setTimeout(fn, ms));
    this.clearTimer = deps.clearTimer ?? ((h) => clearTimeout(h as ReturnType<typeof setTimeout>));
    this.random = deps.random ?? Math.random;
  }

  getState = (): ControllerState => this.state;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  };

  /** Who the configuration is for: `${userId}:${orgId}`, or null when signed out. Idempotent. */
  setIdentity(identity: string | null): void {
    if (this.disposed || identity === this.state.identity) return;
    this.generation++;
    this.inflight = null;
    this.stopTimers();
    this.raw = null;
    this.lastAttemptAt = 0;
    if (identity === null) {
      this.deps.cache.clear();
      this.set({ ...INITIAL, tick: this.state.tick + 1 });
      return;
    }
    const loaded = this.deps.cache.load(identity, this.now());
    if (loaded.kind === "corrupt") this.deps.log?.("cache_corrupt", { reason: loaded.reason });
    if (loaded.kind === "expired") this.deps.log?.("cache_expired");
    const hit = loaded.kind === "hit" ? loaded : null;
    this.raw = hit?.raw ?? null;
    this.set({
      identity,
      config: hit?.config ?? null,
      source: hit ? "cache" : "none",
      loading: !hit,
      lastCheckedAt: hit?.fetchedAt ?? null,
      lastError: loaded.kind === "corrupt" ? "cache_corrupt" : null,
      failures: 0,
      tick: this.state.tick + 1,
    });
    this.armExpiry();
    void this.refresh();
  }

  /** One network attempt, single-flight. Safe to call from anywhere, any number of times. */
  refresh(): Promise<void> {
    if (this.disposed || !this.state.identity) return Promise.resolve();
    if (this.inflight) return this.inflight;
    const gen = this.generation;
    const identity = this.state.identity;
    this.lastAttemptAt = this.now();
    const run = (async () => {
      try {
        const outcome = await this.deps.fetchConfig({ etag: this.state.config?.etag ?? null });
        if (gen !== this.generation) return; // identity changed while in flight: this answer is for someone else
        if (outcome.status === "not_modified") {
          if (!this.state.config) return this.fail(gen, "unexpected_not_modified");
          const t = this.now();
          this.deps.cache.save(identity, this.raw, t);
          this.set({ source: "network", lastCheckedAt: t, lastError: null, failures: 0, loading: false });
          this.scheduleNext();
          this.armExpiry();
          return;
        }
        const parsed = parseClientConfig(outcome.body, this.deps.platform ?? "desktop");
        if (!parsed.ok) {
          this.deps.log?.("response_invalid", { reason: parsed.reason });
          return this.fail(gen, "invalid_response");
        }
        if (parsed.ignoredFeatureIds > 0) this.deps.log?.("unknown_feature_ids_ignored", { count: parsed.ignoredFeatureIds });
        const t = this.now();
        this.raw = outcome.body;
        this.deps.cache.save(identity, outcome.body, t);
        this.set({
          config: parsed.config,
          source: "network",
          loading: false,
          lastCheckedAt: t,
          lastError: null,
          failures: 0,
          tick: this.state.tick + 1,
        });
        this.scheduleNext();
        this.armExpiry();
      } catch (e) {
        if (gen !== this.generation) return;
        this.fail(gen, classify(e), retryAfterOf(e));
      }
    })().finally(() => {
      if (gen === this.generation) this.inflight = null;
    });
    this.inflight = run;
    return run;
  }

  /** The window was shown again, the network came back, or the machine woke. Cheap and rate-limited. */
  notifyResume(): void {
    if (this.disposed || !this.state.identity) return;
    this.checkExpiry();
    const ttl = (this.state.config?.ttlSeconds ?? 900) * 1000;
    const sinceCheck = this.now() - (this.state.lastCheckedAt ?? 0);
    const sinceAttempt = this.now() - this.lastAttemptAt;
    if (sinceCheck >= ttl && sinceAttempt >= MIN_ATTEMPT_GAP_MS) void this.refresh();
    else if (this.state.failures > 0 && sinceAttempt >= MIN_ATTEMPT_GAP_MS) void this.refresh();
  }

  dispose(): void {
    this.disposed = true;
    this.generation++;
    this.stopTimers();
    this.listeners.clear();
  }

  // ── internals ──────────────────────────────────────────────────────────────

  private fail(gen: number, reason: string, retryAfterMs?: number): void {
    if (gen !== this.generation) return;
    const failures = this.state.failures + 1;
    this.deps.log?.("refresh_failed", { reason, failures });
    this.set({ lastError: reason, failures, loading: false });
    const backoff = Math.min(BACKOFF_BASE_MS * 2 ** (failures - 1), BACKOFF_MAX_MS);
    this.schedule(Math.max(retryAfterMs ?? 0, this.jitter(backoff)));
  }

  private scheduleNext(): void {
    const ttl = (this.state.config?.ttlSeconds ?? 900) * 1000;
    this.schedule(this.jitter(ttl));
  }

  private jitter(ms: number): number {
    return Math.round(ms * (0.9 + this.random() * 0.2));
  }

  private schedule(ms: number): void {
    if (this.refreshTimer !== null) this.clearTimer(this.refreshTimer);
    this.refreshTimer = this.setTimer(() => {
      this.refreshTimer = null;
      void this.refresh();
    }, Math.min(Math.max(ms, 1_000), MAX_TIMER_MS));
  }

  /** Wake when the config hard-expires or the notice expires, whichever is first (and at least every 6 h). */
  private armExpiry(): void {
    if (this.expiryTimer !== null) this.clearTimer(this.expiryTimer);
    this.expiryTimer = null;
    const { config, lastCheckedAt } = this.state;
    if (!config || lastCheckedAt === null) return;
    const wakes = [lastCheckedAt + config.maxStaleSeconds * 1000];
    if (config.notice?.expiresAt) {
      const t = Date.parse(config.notice.expiresAt);
      if (Number.isFinite(t)) wakes.push(t);
    }
    const wait = Math.min(...wakes) - this.now();
    this.expiryTimer = this.setTimer(
      () => {
        this.expiryTimer = null;
        this.checkExpiry();
        this.set({ tick: this.state.tick + 1 });
        this.armExpiry();
      },
      Math.min(Math.max(wait + 50, 1_000), MAX_TIMER_MS),
    );
  }

  private checkExpiry(): void {
    const { config, lastCheckedAt, identity } = this.state;
    if (!config || lastCheckedAt === null || !identity) return;
    if (this.now() - lastCheckedAt > config.maxStaleSeconds * 1000) {
      this.deps.log?.("config_expired");
      this.deps.cache.clear();
      this.raw = null;
      this.set({ config: null, source: "none", lastError: "expired", tick: this.state.tick + 1 });
    }
  }

  private stopTimers(): void {
    if (this.refreshTimer !== null) this.clearTimer(this.refreshTimer);
    if (this.expiryTimer !== null) this.clearTimer(this.expiryTimer);
    this.refreshTimer = this.expiryTimer = null;
  }

  private set(patch: Partial<ControllerState>): void {
    this.state = { ...this.state, ...patch };
    for (const l of [...this.listeners]) l();
  }
}

function classify(e: unknown): string {
  const status = (e as { status?: unknown } | null)?.status;
  if (typeof status === "number") return status === 408 ? "timeout" : `http_${status}`;
  return "network";
}

function retryAfterOf(e: unknown): number | undefined {
  const ms = (e as { retryAfterMs?: unknown } | null)?.retryAfterMs;
  return typeof ms === "number" && Number.isFinite(ms) && ms > 0 ? Math.min(ms, BACKOFF_MAX_MS) : undefined;
}
