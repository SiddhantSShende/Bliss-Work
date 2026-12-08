import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import type { KeyValueStore } from "./cache";

/** The payload the Python server produces (contracts/desktop-ota), as a mutable copy. */
export function goldenPayload(): Record<string, any> {
  const f = JSON.parse(readFileSync(resolve(process.cwd(), "../../contracts/desktop-ota/client-config.v1.golden.json"), "utf8"));
  return structuredClone(f.expected);
}

/** A payload with everything on and no policy: the "nothing configured" shape, with a chosen etag/version. */
export function plainPayload(over: Record<string, any> = {}): Record<string, any> {
  const p = goldenPayload();
  for (const k of Object.keys(p.features)) p.features[k] = true;
  p.killSwitches = [];
  p.ui = { dashboardWidgets: { order: [...p.ui.dashboardWidgets.order], hidden: [] }, notice: null };
  p.version = null;
  return { ...p, ...over };
}

export class MemoryStore implements KeyValueStore {
  data = new Map<string, string>();
  getItem(k: string) {
    return this.data.get(k) ?? null;
  }
  setItem(k: string, v: string) {
    this.data.set(k, v);
  }
  removeItem(k: string) {
    this.data.delete(k);
  }
}
