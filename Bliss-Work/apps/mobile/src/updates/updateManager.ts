/**
 * Controlled OTA update flow (EAS Update via expo-updates). Framework-free; every dependency is injected.
 *
 * WHAT IT DOES
 *   check  -> download (in the background) -> state "ready" -> the USER applies it ("Restart now"), when the app is idle.
 *
 * SAFE-POINT RULES (this is the whole point of the class)
 *   - It never calls reload on its own. The only automatic application of a downloaded update is expo-updates' own
 *     behaviour: it runs on the NEXT COLD START (launch wait is 0 ms, so a launch is never blocked on the network).
 *   - `apply()` refuses while `isBusy()` reports an active call, meeting, upload or send. The refusal is a normal outcome
 *     ("busy"), not an error; the banner explains it.
 *   - A check never interrupts anything: it is one cheap manifest request. The download happens in the background.
 *   - Failures are quiet and retained: state "error" with the reason, exponential back-off (5 min -> 6 h), the app keeps
 *     running the bundle it has. A failed download never leaves a half-applied update (expo-updates is transactional).
 *   - Checks are throttled (>= MIN_CHECK_GAP_MS apart) so foreground/background flapping does not hammer the CDN.
 *   - Rollback: a server-side rollback directive (`eas update:rollback`, or republishing a previous update) arrives through the
 *     same check/fetch path; `isRollBackToEmbedded` is surfaced in `state.rollback` so the banner can say so.
 *   - Disabled/dev/unlinked builds: state "unsupported", every method is a no-op.
 *
 * WHAT IT IS NOT
 *   It does not decide compatibility: the runtime version does (the server only ever serves an update whose runtime equals
 *   the binary's). It is not a security control and it does not gate features (see featureControl/).
 */
import type { UpdatesAdapter } from './updatesAdapter';

export type UpdateStatus = 'unsupported' | 'idle' | 'checking' | 'downloading' | 'ready' | 'error';

export interface UpdateState {
  status: UpdateStatus;
  /** The downloaded update is a rollback to the embedded bundle. */
  rollback: boolean;
  lastCheckedAt: number | null;
  lastError: string | null;
  failures: number;
  /** The user asked to apply but the app was busy. Cleared on the next idle attempt or dismissal. */
  blockedByBusy: boolean;
}

export type ApplyResult = 'reloading' | 'busy' | 'nothing_to_apply' | 'unsupported' | 'failed';

export const MIN_CHECK_GAP_MS = 15 * 60_000;
export const ERROR_BACKOFF_BASE_MS = 5 * 60_000;
export const ERROR_BACKOFF_MAX_MS = 6 * 60 * 60_000;

export interface UpdateManagerDeps {
  adapter: UpdatesAdapter;
  /** True while a call, meeting, upload or in-flight send makes a restart harmful. */
  isBusy: () => boolean;
  now?: () => number;
  log?: (event: string, data?: Record<string, unknown>) => void;
}

const INITIAL = (supported: boolean): UpdateState => ({
  status: supported ? 'idle' : 'unsupported',
  rollback: false,
  lastCheckedAt: null,
  lastError: null,
  failures: 0,
  blockedByBusy: false,
});

export class UpdateManager {
  private state: UpdateState;
  private readonly listeners = new Set<() => void>();
  private inflight: Promise<void> | null = null;
  private nextAllowedAt = 0;
  private readonly now: () => number;

  constructor(private readonly deps: UpdateManagerDeps) {
    this.now = deps.now ?? Date.now;
    this.state = INITIAL(deps.adapter.canUpdate);
  }

  getState = (): UpdateState => this.state;

  subscribe = (l: () => void): (() => void) => {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  };

  /**
   * Look for an update and, if there is one, download it. Single-flight and throttled; safe to call from anywhere
   * (app start, return to foreground, a "check now" button). `force` skips the throttle but not single-flight.
   */
  check(opts: { force?: boolean } = {}): Promise<void> {
    if (!this.deps.adapter.canUpdate) return Promise.resolve();
    if (this.inflight) return this.inflight;
    if (this.state.status === 'ready') return Promise.resolve(); // already holding one: do not download again
    if (!opts.force && this.now() < this.nextAllowedAt) return Promise.resolve();
    const run = this.run().finally(() => {
      this.inflight = null;
    });
    this.inflight = run;
    return run;
  }

  private async run(): Promise<void> {
    const { adapter, log } = this.deps;
    this.set({ status: 'checking', lastError: null });
    try {
      const check = await adapter.check();
      this.nextAllowedAt = this.now() + MIN_CHECK_GAP_MS;
      if (!check.actionable) {
        this.set({ status: 'idle', lastCheckedAt: this.now(), failures: 0 });
        return;
      }
      this.set({ status: 'downloading', lastCheckedAt: this.now() });
      const fetched = await adapter.fetch();
      if (!fetched.downloaded) {
        this.set({ status: 'idle', failures: 0 });
        return;
      }
      log?.('update_ready', { rollback: fetched.isRollBackToEmbedded });
      this.set({ status: 'ready', rollback: fetched.isRollBackToEmbedded, failures: 0, lastError: null });
    } catch (e) {
      const failures = this.state.failures + 1;
      const backoff = Math.min(ERROR_BACKOFF_BASE_MS * 2 ** (failures - 1), ERROR_BACKOFF_MAX_MS);
      this.nextAllowedAt = this.now() + backoff;
      log?.('update_failed', { failures });
      // Reason is a short class only: never a URL, header or stack.
      this.set({ status: 'error', failures, lastError: errorClass(e), lastCheckedAt: this.now() });
    }
  }

  /** The user pressed "Restart now". Reloads only when the downloaded update exists AND nothing important is running. */
  async apply(): Promise<ApplyResult> {
    if (!this.deps.adapter.canUpdate) return 'unsupported';
    if (this.state.status !== 'ready') return 'nothing_to_apply';
    if (this.deps.isBusy()) {
      this.set({ blockedByBusy: true });
      return 'busy';
    }
    this.set({ blockedByBusy: false });
    try {
      await this.deps.adapter.reload();
      return 'reloading';
    } catch (e) {
      this.deps.log?.('reload_failed', { reason: errorClass(e) });
      // The downloaded update is still on disk: stay "ready" so the user can retry, and it still applies on next cold start.
      this.set({ failures: this.state.failures + 1, lastError: errorClass(e) });
      return 'failed';
    }
  }

  /** "Later": hide the busy explanation. The update stays downloaded and applies on the next cold start. */
  dismissBusyNotice(): void {
    if (this.state.blockedByBusy) this.set({ blockedByBusy: false });
  }

  private set(patch: Partial<UpdateState>): void {
    this.state = { ...this.state, ...patch };
    for (const l of [...this.listeners]) l();
  }
}

function errorClass(e: unknown): string {
  const code = (e as { code?: unknown } | null)?.code;
  if (typeof code === 'string' && /^[A-Z0-9_]{1,40}$/.test(code)) return code;
  return 'ERR_UPDATE';
}
