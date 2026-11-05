/**
 * Delivers the outbox to telemetry-svc. Same contract as TelemetryQueue and for
 * the same reason: telemetry is the least important thing this app does, so it
 * never throws, never blocks the UI, and never grows without bound (the outbox
 * owns the bound).
 *
 * What it adds is the acknowledgement rule. A 200 settles EVERY interval in the
 * batch — stored, already stored (a resend) or permanently refused (`rejected`,
 * e.g. the org switched tracking off) — so all of them leave the outbox. Anything
 * else leaves them in place for the next attempt, with backoff. A 4xx that no
 * retry could fix (the server's contract moved on from this client) is dropped
 * rather than retried forever; auth, throttling and timeouts are not.
 */
import { ApiError, type ActivityPlatform, type IntervalAck, type IntervalBatch } from "@taskboard/shared";
import type { IntervalOutbox } from "./intervalOutbox";

/** Under the 64 KiB a keepalive request may carry (≈300 B per interval). */
export const UPLOAD_BATCH = 100;
const BACKOFF_BASE_MS = 30_000;
const BACKOFF_MAX_MS = 120_000;
/**
 * 4xx statuses that mean "not now", not "never". 404/405 are here because the
 * likeliest cause is a client rolled out ahead of its server (the route does not
 * exist yet), which is a deploy-order accident, not a verdict on the data.
 */
const RETRYABLE_4XX = new Set([401, 403, 404, 405, 408, 409, 425, 429]);
/** A flush drains at most this many batches, so one call cannot monopolise the network. */
const MAX_BATCHES_PER_FLUSH = 5;
const UPLOAD_LOCK = "bw-activity-upload";

export interface UploaderDeps {
  outbox: IntervalOutbox;
  send: (batch: IntervalBatch) => Promise<IntervalAck>;
  deviceId: () => string;
  platform: ActivityPlatform;
  /** Whether a request sent now has any chance of landing (online, live token). */
  isReady?: () => Promise<boolean>;
  now?: () => number;
}

export class IntervalUploader {
  private inFlight = false;
  private failures = 0;
  private retryNotBefore = 0;
  /** The batch id last used for this exact set of interval ids, reused on a retry. */
  private lastBatch: { key: string; batchId: string } | null = null;

  constructor(private readonly deps: UploaderDeps) {}

  /** Forget retry state (sign-in / sign-out). */
  reset(): void {
    this.failures = 0;
    this.retryNotBefore = 0;
    this.lastBatch = null;
  }

  clearBackoff(): void {
    this.failures = 0;
    this.retryNotBefore = 0;
  }

  /**
   * Resolves true when the outbox was fully delivered. `final`: the goodbye — skips the gates, one try.
   *
   * One tab delivers at a time (a Web Lock shared by every tab of the profile). The outbox is shared
   * too, so whichever tab holds the lock delivers everybody's intervals — including those a tab left
   * behind when it died. Without Web Locks every tab simply tries; the server stores each interval
   * once either way, because its id is deterministic. A tab that does not get the lock is not failing:
   * it reports "not delivered" without backing off.
   */
  async flush(opts: { final?: boolean } = {}): Promise<boolean> {
    const locks = (globalThis.navigator as Navigator | undefined)?.locks;
    if (!locks?.request) return this.flushLocked(opts);
    try {
      const got = await locks.request(UPLOAD_LOCK, { ifAvailable: true }, async (lock) => {
        if (!lock) return null; // another tab is delivering
        return this.flushLocked(opts);
      });
      return got ?? (await this.deps.outbox.size()) === 0;
    } catch {
      return this.flushLocked(opts); // locks unusable: fall back to trying
    }
  }

  private async flushLocked(opts: { final?: boolean }): Promise<boolean> {
    const { outbox } = this.deps;
    // Taken synchronously, BEFORE the first await: two flushes started in the same tick must not
    // both get past this line and send the same batch.
    if (this.inFlight) return false;
    this.inFlight = true;
    try {
      if ((await outbox.size()) === 0) return true;
      const now = this.deps.now ?? Date.now;
      if (!opts.final && now() < this.retryNotBefore) return false;
      if (!opts.final && this.deps.isReady) {
        let ready = false;
        try {
          ready = await this.deps.isReady();
        } catch {
          /* a throwing gate means "not ready" */
        }
        if (!ready) return this.fail(now);
      }
      for (let n = 0; n < (opts.final ? 1 : MAX_BATCHES_PER_FLUSH) && (await outbox.size()) > 0; n++) {
        if (!(await this.sendOne(now))) return false;
      }
      return (await outbox.size()) === 0;
    } finally {
      this.inFlight = false;
    }
  }

  private async sendOne(now: () => number): Promise<boolean> {
    const { outbox, deviceId, platform } = this.deps;
    const intervals = await outbox.peek(UPLOAD_BATCH);
    if (intervals.length === 0) return true;
    const ids = intervals.map((i) => i.id);
    const key = ids.join(",");
    // A retry of the same content keeps its batch id, so the server can tell it is the same attempt.
    const batchId = this.lastBatch?.key === key ? this.lastBatch.batchId : crypto.randomUUID();
    this.lastBatch = { key, batchId };
    try {
      await this.deps.send({
        deviceId: deviceId(),
        batchId,
        clientNow: new Date(now()).toISOString(),
        platform,
        intervals,
      });
      await outbox.ack(ids);
      this.lastBatch = null;
      this.clearBackoff();
      return true;
    } catch (err) {
      if (err instanceof ApiError && err.status >= 400 && err.status < 500 && !RETRYABLE_4XX.has(err.status)) {
        // The server will never accept these as sent. Keeping them would block everything behind them.
        await outbox.ack(ids);
        this.lastBatch = null;
        return true;
      }
      return this.fail(now);
    }
  }

  private fail(now: () => number): false {
    this.failures += 1;
    const delay = Math.min(BACKOFF_BASE_MS * 2 ** (this.failures - 1), BACKOFF_MAX_MS);
    // Jitter downward only, so the cap holds and a fleet that failed together does not retry together.
    this.retryNotBefore = now() + delay - Math.random() * delay * 0.2;
    return false;
  }
}
