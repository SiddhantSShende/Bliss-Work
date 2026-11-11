/**
 * Desktop sticky-note task pins (sticky-svc). OPTIONAL feature: every
 * method here treats an absent `stickyBase` as "not deployed on this
 * platform" (mobile has no sticky-note surface) rather than throwing.
 *
 * NOTE: `taskInbox`/`taskAssigned`/`tasksSticky` on `ApiClient` are a
 * SEPARATE, Tasks-domain concern — despite the "sticky" family resemblance
 * in `tasksSticky`'s name, all three call `taskListAllPages()` against
 * `cfg.taskBase`, not `cfg.stickyBase`. They stay on `ApiClient` untouched;
 * do not confuse them with this file's methods when extracting Tasks later.
 *
 * Extracted from ApiClient (ARCH-01 remediation, pilot domain #2) — method
 * names/signatures/behavior are unchanged, only the home file moved.
 */
import { z } from "zod";
import type { ApiConfig, CoreTransport } from "./core";

const StickyPinStateSchema = z.enum(["PINNED", "UNPINNED"]);
/** sticky-svc's answer to PUT/DELETE /sticky/pins/{taskId}. `state` is CLOSED
 *  once the task has finished — the lifecycle's doing, never an Unpin. */
const StickyPinStateResultSchema = z.object({
  taskId: z.string(),
  state: z.enum(["PINNED", "UNPINNED", "CLOSED"]),
  updatedAt: z.string(),
});
export type StickyPinStateResult = z.infer<typeof StickyPinStateResultSchema>;

/** Mirrors the largest page task-svc/sticky-svc will serve (_MAX_LIMIT in
 *  tasks_read.py) — same values as ApiClient's own taskListAllPages, kept
 *  as a separate copy here rather than shared, since these two pagination
 *  loops belong to different domains that happen to agree on page size. */
const STICKY_LIST_PAGE_SIZE = 100;
const STICKY_LIST_MAX_PAGES = 20;

export class StickyClient {
  constructor(
    private readonly core: CoreTransport,
    private readonly cfg: ApiConfig,
  ) {}

  /**
   * Task ids sticky-svc says still have an open commitment for this user.
   *
   * The AUTHORITATIVE pinned set, and durable in a way the client-local one
   * never was: it survives a reinstall and is the same on every device. Returns
   * null when no stickyBase is configured, so callers can fall through to the
   * task-svc-only behaviour rather than treating "not deployed" as "no pins".
   */
  async stickyPins(): Promise<string[] | null> {
    if (!this.cfg.stickyBase) return null;
    const rows = await this.core.req(
      this.cfg.stickyBase,
      "/api/v1/sticky/pins",
      {},
      z.array(z.object({ taskId: z.string() })),
    );
    return rows.map((r) => r.taskId);
  }
  /**
   * The caller's open pins WITH the user's own choice on each: the ids the user
   * has PINNED and the ids they have explicitly UNPINNED. Authoritative server
   * state — what Web and Desktop both render from, so a pin made on one is the
   * pin on the other.
   *
   * Walks the pages (bounded like taskListAllPages) so a user past one page of
   * commitments does not silently lose the rest. Null when no stickyBase is
   * configured, so a caller can tell "not deployed" from "no pins".
   */
  async stickyPinStates(): Promise<{ pinned: string[]; unpinned: string[] } | null> {
    const base = this.cfg.stickyBase;
    if (!base) return null;
    const pinned: string[] = [];
    const unpinned: string[] = [];
    for (let page = 0; page < STICKY_LIST_MAX_PAGES; page++) {
      const batch = await this.core.req(
        base,
        `/api/v1/sticky/pins?includeUnpinned=true&limit=${STICKY_LIST_PAGE_SIZE}&offset=${page * STICKY_LIST_PAGE_SIZE}`,
        {},
        z.array(z.object({ taskId: z.string(), pinState: StickyPinStateSchema.default("PINNED") })),
      );
      for (const r of batch) (r.pinState === "UNPINNED" ? unpinned : pinned).push(r.taskId);
      if (batch.length < STICKY_LIST_PAGE_SIZE) break;
    }
    return { pinned, unpinned };
  }
  /**
   * Pin — or RE-pin — a task: the user's explicit choice, stored server-side and
   * pushed to all their devices. Idempotent (a target state, not a toggle), so a
   * retry cannot invert it. 409 when the task has already finished; 404 when it
   * is not assigned to the caller. Rejects when no stickyBase is configured —
   * there is deliberately no local fallback, since a pin only one device knows
   * about is the bug this exists to fix.
   */
  stickyPin(taskId: string) {
    return this.stickyPinWrite(taskId, "PUT");
  }
  /** Unpin a task. The commitment is untouched; `stickyPin` brings the note back. */
  stickyUnpin(taskId: string) {
    return this.stickyPinWrite(taskId, "DELETE");
  }
  private stickyPinWrite(taskId: string, method: "PUT" | "DELETE") {
    if (!this.cfg.stickyBase) return Promise.reject(new Error("sticky service is not configured"));
    return this.core.req(
      this.cfg.stickyBase,
      `/api/v1/sticky/pins/${encodeURIComponent(taskId)}`,
      { method },
      StickyPinStateResultSchema,
    );
  }
  /**
   * Confirm a note actually reached this user's screen.
   *
   * This is what stops services/sticky-relay nudging forever: an open pin with
   * no delivery confirmation is the only thing it acts on. Fire-and-forget —
   * a failure here costs at most one redundant nudge, which is far cheaper
   * than letting it break the note that was just shown.
   */
  async stickyAckDelivery(taskId: string): Promise<void> {
    if (!this.cfg.stickyBase) return;
    await this.core.req(
      this.cfg.stickyBase,
      `/api/v1/sticky/pins/${encodeURIComponent(taskId)}/ack-delivery`,
      { method: "POST" },
      z.unknown(),
    );
  }
}
