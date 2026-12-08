import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { FEATURES, FEATURE_IDS, LANDING_ORDER, LANDING_PATH, NAV_MODULE, WIDGET_IDS } from "./catalogue";

// vitest runs with cwd = packages/app (jsdom has no file: import.meta.url).
const SERVER = resolve(process.cwd(), "../../services/auth-svc/app/feature_control/catalogue.py");
const server = readFileSync(SERVER, "utf8");

/** FeatureDef("id", "kind", "description", ... parent="x", default=False, fail_closed=True ...) */
function serverFeatures() {
  const out: Record<string, { kind: string; parent?: string; default: boolean; failClosed: boolean }> = {};
  const block = server.slice(server.indexOf("FEATURES: tuple"), server.indexOf("FEATURES_BY_ID"));
  for (const piece of block.split("FeatureDef(").slice(1)) {
    const head = /^\s*"([a-z0-9_.]+)",\s*"(module|feature)"/.exec(piece);
    if (!head) throw new Error("unparseable FeatureDef: " + piece.slice(0, 80));
    out[head[1]!] = {
      kind: head[2]!,
      parent: /parent="([^"]+)"/.exec(piece)?.[1],
      default: !/default=False/.test(piece),
      failClosed: /fail_closed=True/.test(piece),
    };
  }
  return out;
}

describe("client catalogue mirrors the server catalogue (drift guard)", () => {
  const srv = serverFeatures();

  it("registers exactly the same ids", () => {
    expect(Object.keys(srv).sort()).toEqual([...FEATURE_IDS].sort());
  });

  it("agrees on kind, parent, default and fail-closed for every id", () => {
    for (const id of FEATURE_IDS) {
      const s = srv[id]!;
      expect(FEATURES[id].kind, id).toBe(s.kind);
      expect(FEATURES[id].parent, id).toBe(s.parent);
      expect(FEATURES[id].fallback, id).toBe(s.default);
      expect(FEATURES[id].failClosed, id).toBe(s.failClosed);
    }
  });

  it("lists the same dashboard widgets in the same order", () => {
    const m = /DASHBOARD_WIDGETS: tuple\[str, \.\.\.\] = \(([\s\S]*?)\)\n/.exec(server);
    const ids = [...m![1]!.matchAll(/"([A-Za-z]+)"/g)].map((x) => x[1]);
    expect(ids).toEqual([...WIDGET_IDS]);
  });

  it("agrees on the schema version and refresh bounds", () => {
    expect(server).toMatch(/SCHEMA_VERSION = 1\b/);
    expect(server).toMatch(/TTL_MIN, TTL_MAX, TTL_DEFAULT = 300, 86_400, 900/);
    expect(server).toMatch(/MAX_STALE_MIN, MAX_STALE_MAX, MAX_STALE_DEFAULT = 3_600, 2_592_000, 604_800/);
  });
});

describe("navigation wiring", () => {
  it("every nav module is a registered module and none of the critical sections is gated", () => {
    for (const id of Object.values(NAV_MODULE)) expect(FEATURES[id].kind).toBe("module");
    for (const critical of ["settings", "org", "billing", "login", "mfa"]) expect(NAV_MODULE[critical]).toBeUndefined();
  });

  it("every landing target is a registered module with a path", () => {
    for (const id of LANDING_ORDER) {
      expect(FEATURES[id].kind).toBe("module");
      expect(LANDING_PATH[id]).toMatch(/^\/app\//);
    }
  });
});
