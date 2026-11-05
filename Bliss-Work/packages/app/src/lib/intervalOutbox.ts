/**
 * Where finished activity intervals wait to be delivered.
 *
 * ── Durable, transactional, and safe across tabs ────────────────────────────
 * Backed by IndexedDB with ONE RECORD PER INTERVAL, keyed by the interval's id.
 * The first version kept the whole queue as one JSON array in a single
 * localStorage key and rewrote it on every change; two tabs doing that lose each
 * other's writes (last writer wins — measured: 5 of 14 intervals missing from
 * storage after alternating two tabs). Here a tab only ever inserts or deletes
 * ITS OWN keys, each in its own transaction, so tabs cannot overwrite one another
 * and a tab that dies mid-write leaves either the whole record or none of it.
 *
 *  - ack-based: an interval leaves only when the server has settled it (`ack`).
 *  - idempotent: put() upserts by id (never two copies locally), and the server
 *    derives a deterministic id from it, so delivering twice stores once.
 *  - shared: every tab of the profile reads the same store, so whichever tab is
 *    alive delivers a dead tab's leftovers (see intervalUploader's Web Lock).
 *  - owned: a record carries its user; anything belonging to another user is
 *    discarded at attach and never delivered (the server attributes by the
 *    sender's token, so a previous user's backlog would be credited to the wrong person).
 *  - bounded in count and age (the server refuses anything older than 7 days).
 *
 * Where IndexedDB is unavailable (some private modes) or fails, it degrades to
 * memory: intervals are still delivered during this page's life and `durable`
 * says false. It never throws into the UI.
 */
import { INTERVAL_LIMITS, parseWireInterval, type WireInterval } from "@taskboard/shared";

/** Beyond this the OLDEST go: the recent past is what a person would look at. */
export const MAX_OUTBOX = 2_000;
const DB_NAME = "bw-activity";
const STORE = "intervals";
/** The pre-IndexedDB location. Removed on attach so no stale queue lingers. */
const LEGACY_LOCALSTORAGE_KEY = "bw.activity.outbox.v1";

interface Rec {
  id: string;
  owner: string;
  endedMs: number;
  iv: WireInterval;
}

/** The minimum a store must do. Every method is atomic on its own. */
export interface OutboxBackend {
  readonly durable: boolean;
  put(rec: Rec): Promise<void>;
  delete(ids: string[]): Promise<void>;
  /** Oldest first. */
  list(owner: string, max: number): Promise<Rec[]>;
  count(owner: string): Promise<number>;
  deleteOtherOwners(owner: string): Promise<void>;
  deleteOwner(owner: string): Promise<void>;
  deleteEndedBefore(owner: string, cutoffMs: number): Promise<void>;
  trimOldest(owner: string, keep: number): Promise<void>;
}

// ── in-memory backend: the fallback, and the shape tests run against ─────────
export class MemoryBackend implements OutboxBackend {
  readonly durable = false;
  private readonly recs = new Map<string, Rec>();
  async put(rec: Rec) {
    this.recs.set(rec.id, rec);
  }
  async delete(ids: string[]) {
    for (const id of ids) this.recs.delete(id);
  }
  private owned(owner: string) {
    return [...this.recs.values()].filter((r) => r.owner === owner).sort((a, b) => a.endedMs - b.endedMs || (a.id < b.id ? -1 : 1));
  }
  async list(owner: string, max: number) {
    return this.owned(owner).slice(0, max);
  }
  async count(owner: string) {
    return this.owned(owner).length;
  }
  async deleteOtherOwners(owner: string) {
    for (const r of [...this.recs.values()]) if (r.owner !== owner) this.recs.delete(r.id);
  }
  async deleteOwner(owner: string) {
    for (const r of this.owned(owner)) this.recs.delete(r.id);
  }
  async deleteEndedBefore(owner: string, cutoffMs: number) {
    for (const r of this.owned(owner)) if (r.endedMs <= cutoffMs) this.recs.delete(r.id);
  }
  async trimOldest(owner: string, keep: number) {
    const all = this.owned(owner);
    for (const r of all.slice(0, Math.max(0, all.length - keep))) this.recs.delete(r.id);
  }
}

/** Shared by every outbox in this page when IndexedDB is absent, so a re-mounted bridge sees the same queue (as a reload would with the real thing). */
let sharedMemory = new MemoryBackend();
export function resetSharedMemoryBackendForTests(): void {
  sharedMemory = new MemoryBackend();
}

// ── IndexedDB backend ────────────────────────────────────────────────────────
const wrap = <T>(r: IDBRequest<T>): Promise<T> =>
  new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });
const done = (tx: IDBTransaction): Promise<void> =>
  new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error);
    tx.onabort = () => reject(tx.error ?? new Error("transaction aborted"));
  });

export class IdbBackend implements OutboxBackend {
  readonly durable = true;
  private constructor(private readonly db: IDBDatabase) {}

  static async open(factory: IDBFactory = indexedDB): Promise<IdbBackend> {
    const req = factory.open(DB_NAME, 1);
    req.onupgradeneeded = () => {
      const store = req.result.createObjectStore(STORE, { keyPath: "id" });
      store.createIndex("owner", "owner");
      store.createIndex("ownerEnded", ["owner", "endedMs"]);
    };
    const db = await wrap(req);
    // Another tab upgrading the schema must not be blocked by this one.
    db.onversionchange = () => db.close();
    return new IdbBackend(db);
  }

  private range(owner: string, hi = Number.MAX_SAFE_INTEGER) {
    return IDBKeyRange.bound([owner, 0], [owner, hi]);
  }

  async put(rec: Rec) {
    const tx = this.db.transaction(STORE, "readwrite");
    tx.objectStore(STORE).put(rec);
    await done(tx);
  }
  async delete(ids: string[]) {
    if (ids.length === 0) return;
    const tx = this.db.transaction(STORE, "readwrite");
    for (const id of ids) tx.objectStore(STORE).delete(id);
    await done(tx);
  }
  async list(owner: string, max: number) {
    const tx = this.db.transaction(STORE, "readonly");
    const out: Rec[] = [];
    await new Promise<void>((resolve, reject) => {
      const cur = tx.objectStore(STORE).index("ownerEnded").openCursor(this.range(owner));
      cur.onsuccess = () => {
        const c = cur.result;
        if (!c || out.length >= max) return resolve();
        out.push(c.value as Rec);
        c.continue();
      };
      cur.onerror = () => reject(cur.error);
    });
    return out;
  }
  async count(owner: string) {
    return wrap(this.db.transaction(STORE, "readonly").objectStore(STORE).index("ownerEnded").count(this.range(owner)));
  }
  private async deleteWhere(open: (s: IDBObjectStore) => IDBRequest<IDBCursorWithValue | null>, limit = Infinity) {
    const tx = this.db.transaction(STORE, "readwrite");
    let n = 0;
    await new Promise<void>((resolve, reject) => {
      const cur = open(tx.objectStore(STORE));
      cur.onsuccess = () => {
        const c = cur.result;
        if (!c || n >= limit) return resolve();
        c.delete();
        n++;
        c.continue();
      };
      cur.onerror = () => reject(cur.error);
    });
    await done(tx);
  }
  async deleteOtherOwners(owner: string) {
    // owner < x  ∪  owner > x : two ranges over the owner index, one transaction each.
    await this.deleteWhere((s) => s.index("owner").openCursor(IDBKeyRange.upperBound(owner, true)));
    await this.deleteWhere((s) => s.index("owner").openCursor(IDBKeyRange.lowerBound(owner, true)));
  }
  async deleteOwner(owner: string) {
    await this.deleteWhere((s) => s.index("owner").openCursor(IDBKeyRange.only(owner)));
  }
  async deleteEndedBefore(owner: string, cutoffMs: number) {
    await this.deleteWhere((s) => s.index("ownerEnded").openCursor(this.range(owner, cutoffMs)));
  }
  async trimOldest(owner: string, keep: number) {
    const excess = (await this.count(owner)) - keep;
    if (excess > 0) await this.deleteWhere((s) => s.index("ownerEnded").openCursor(this.range(owner)), excess);
  }
}

/** IndexedDB if it works here, else the shared in-memory fallback. Never throws. */
async function openBackend(): Promise<OutboxBackend> {
  try {
    if (typeof indexedDB === "undefined") return sharedMemory;
    return await IdbBackend.open();
  } catch {
    return sharedMemory;
  }
}

export class IntervalOutbox {
  private owner: string | null = null;
  private backend: OutboxBackend | null = null;
  private ready: Promise<void> = Promise.resolve();
  /** Pushed but not yet confirmed written. Still delivered if the write is slow or fails. */
  private readonly pending = new Map<string, Rec>();
  private writes: Promise<void> = Promise.resolve();

  constructor(
    private readonly backendFactory: () => Promise<OutboxBackend> = openBackend,
    private readonly now: () => number = Date.now,
  ) {}

  /** False when running on memory only (no IndexedDB, or it failed): a reload would lose the backlog. */
  get durable(): boolean {
    return this.backend?.durable ?? false;
  }

  /**
   * Bind to a user. The owner is set synchronously so pushes made before storage has
   * opened are accepted (they wait in memory and are written once it has).
   */
  attach(owner: string): Promise<void> {
    this.owner = owner;
    this.pending.clear();
    this.ready = (async () => {
      try {
        this.backend = await this.backendFactory();
        await this.backend.deleteOtherOwners(owner);
        await this.backend.deleteEndedBefore(owner, this.now() - INTERVAL_LIMITS.maxAgeMs);
        await this.backend.trimOldest(owner, MAX_OUTBOX);
        globalThis.localStorage?.removeItem(LEGACY_LOCALSTORAGE_KEY);
      } catch {
        this.backend = this.backend ?? sharedMemory;
      }
    })();
    return this.ready;
  }

  /** Forget the user and delete their backlog (sign-out). */
  async detach(): Promise<void> {
    const owner = this.owner;
    this.owner = null;
    this.pending.clear();
    await this.ready;
    await this.writes.catch(() => {});
    if (owner) await this.backend?.deleteOwner(owner).catch(() => {});
  }

  /** Synchronous for the engine's callback; the write is queued. */
  push(interval: WireInterval): void {
    if (!this.owner) return;
    const valid = parseWireInterval(interval);
    if (!valid) return;
    const owner = this.owner;
    const rec: Rec = { id: valid.id, owner, endedMs: Date.parse(valid.endedAt), iv: valid };
    this.pending.set(rec.id, rec);
    this.writes = this.writes
      .then(() => this.ready)
      .then(async () => {
        await this.backend!.put(rec);
        this.pending.delete(rec.id); // now in the store
        await this.backend!.trimOldest(owner, MAX_OUTBOX);
      })
      .catch(() => {
        /* stays in `pending`: delivered from memory this session */
      });
  }

  /** Resolves once every queued write has settled (tests; the final flush). */
  async settle(): Promise<void> {
    await this.writes.catch(() => {});
  }

  /** The oldest `max` intervals, committed and not-yet-written alike, without removing any. */
  async peek(max: number): Promise<WireInterval[]> {
    const owner = this.owner;
    if (!owner) return [];
    await this.ready;
    let stored: Rec[] = [];
    try {
      stored = await this.backend!.list(owner, MAX_OUTBOX);
    } catch {
      /* unreadable: deliver what is in memory */
    }
    const byId = new Map(stored.map((r) => [r.id, r]));
    for (const [id, r] of this.pending) if (r.owner === owner) byId.set(id, r);
    const cutoff = this.now() - INTERVAL_LIMITS.maxAgeMs;
    return [...byId.values()]
      .filter((r) => r.endedMs > cutoff)
      .sort((a, b) => a.endedMs - b.endedMs || (a.id < b.id ? -1 : 1))
      .slice(0, max)
      .map((r) => r.iv);
  }

  /** Remove intervals the server has settled. */
  async ack(ids: Iterable<string>): Promise<void> {
    const gone = [...ids];
    if (gone.length === 0) return;
    for (const id of gone) this.pending.delete(id);
    await this.ready;
    await this.writes.catch(() => {}); // a write still in flight for one of these must land first, then be deleted
    for (const id of gone) this.pending.delete(id);
    try {
      await this.backend!.delete(gone);
    } catch {
      /* it will be re-sent and acknowledged again: delivery is idempotent */
    }
  }

  async size(): Promise<number> {
    const owner = this.owner;
    if (!owner) return 0;
    await this.ready;
    return (await this.peek(MAX_OUTBOX)).length;
  }
}
