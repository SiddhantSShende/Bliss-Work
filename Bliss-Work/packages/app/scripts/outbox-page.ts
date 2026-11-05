// Bundled for a REAL browser by verify-outbox-in-chromium.mjs. The real outbox, backend and uploader.
import { IntervalOutbox } from "../src/lib/intervalOutbox";
import { IntervalUploader } from "../src/lib/intervalUploader";
import { ApiError } from "@taskboard/shared";

let outbox: IntervalOutbox;
let uploader: IntervalUploader;
let seq = 0;
const iso = (ms: number) => new Date(ms).toISOString();
const uuid = () => crypto.randomUUID();
const mk = () => {
  const end = Date.now() - 2_000 - seq * 1_000; // distinct, recent, ending in the past
  seq++;
  return { id: uuid(), state: "ACTIVE" as const, source: "cursor_primary" as const, startedAt: iso(end - 500), endedAt: iso(end), confidence: 90, evidence: ["key" as const] };
};

(window as any).t = {
  async init(owner: string, noLocks = false) {
    if (noLocks) Object.defineProperty(navigator, "locks", { value: undefined, configurable: true });
    outbox = new IntervalOutbox();
    await outbox.attach(owner);
    uploader = new IntervalUploader({
      outbox, deviceId: () => "11111111-1111-4111-8111-111111111111", platform: "web",
      send: async (batch) => {
        const r = await fetch("/telemetry/intervals", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(batch) });
        if (!r.ok) throw new ApiError(r.status, "http " + r.status);
        return r.json();
      },
    });
    return { durable: outbox.durable, locks: !!(navigator as any).locks?.request };
  },
  /** Push n intervals back to back WITHOUT awaiting: as fast as a busy tab would. Returns their ids. */
  push(n: number) {
    const ids: string[] = [];
    for (let i = 0; i < n; i++) {
      const iv = mk();
      ids.push(iv.id);
      outbox.push(iv);
    }
    return ids;
  },
  /** Push one at a time, telling the harness after each is durably written (so a crash can be judged exactly). */
  async pushReporting(n: number) {
    for (let i = 0; i < n; i++) {
      const iv = mk();
      outbox.push(iv);
      await outbox.settle();
      (window as any).committed(iv.id);
    }
  },
  settle: () => outbox.settle(),
  async stored() { return (await outbox.peek(5000)).map((x) => x.id); },
  size: () => outbox.size(),
  flush: (final = false) => uploader.flush({ final }),
  detach: () => outbox.detach(),
};
