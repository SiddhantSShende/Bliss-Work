import { describe, expect, it } from "vitest";
import { FEATURE_IDS, FEATURES, type FeatureId } from "./catalogue";
import { parseClientConfig } from "./schema";
import { pickText, resolveDashboard, resolveFeatures, resolveNotice, resolveVersion } from "./effective";
import { goldenPayload, plainPayload } from "./testSupport";

const cfg = (over: Record<string, any> = {}) => {
  const r = parseClientConfig(plainPayload(over));
  if (!r.ok) throw new Error(r.reason);
  return r.config;
};

describe("resolveFeatures", () => {
  it("with no configuration every v1 feature is ON (pre-OTA behaviour) except deferred External Mail (V2)", () => {
    const f = resolveFeatures(null);
    expect(f["feature.mail.external"]).toBe(false); // DEFERRED FEATURE — EXTERNAL MAIL V2: off until approved
    expect(Object.entries(f).filter(([id]) => id !== "feature.mail.external").every(([, on]) => on)).toBe(true);
  });

  it("External Mail stays off with no configuration and when the server omits the id; only an explicit true turns it on", () => {
    expect(resolveFeatures(null)["feature.mail.external"]).toBe(false);
    const omitted = plainPayload();
    delete omitted.features["feature.mail.external"];
    expect(resolveFeatures(cfg(omitted))["feature.mail.external"]).toBe(false);
    expect(resolveFeatures(cfg(plainPayload()))["feature.mail.external"]).toBe(true);
  });

  it("fail-closed features are OFF when there is no valid configuration, and follow the server once there is", () => {
    const original = FEATURES["feature.tasks.export"];
    (FEATURES as any)["feature.tasks.export"] = { ...original, failClosed: true };
    try {
      expect(resolveFeatures(null)["feature.tasks.export"]).toBe(false);
      expect(resolveFeatures(cfg())["feature.tasks.export"]).toBe(true);
    } finally {
      (FEATURES as any)["feature.tasks.export"] = original;
    }
  });

  it("a missing id takes its fallback (a server that predates the feature)", () => {
    const c = cfg();
    delete (c.features as any)["feature.tasks.export"];
    expect(resolveFeatures(c)["feature.tasks.export"]).toBe(true);
  });

  it("a kill switch wins even if `features` (wrongly) says on", () => {
    const c = cfg({ killSwitches: ["module.mail"] });
    expect(resolveFeatures(c)["module.mail"]).toBe(false);
  });

  it("a disabled module disables its sub-features, never the reverse", () => {
    const off = resolveFeatures(cfg({ features: { ...plainPayload().features, "module.mail": false } }));
    expect(off["module.mail"] || off["feature.mail.external"]).toBe(false);
    const sub = resolveFeatures(cfg({ features: { ...plainPayload().features, "feature.mail.external": false } }));
    expect(sub["module.mail"]).toBe(true);
  });

  it("only registered ids appear, with a boolean each", () => {
    const r = resolveFeatures(cfg());
    expect(Object.keys(r).sort()).toEqual([...FEATURE_IDS].sort());
  });

  it("applies the golden payload exactly as the server computed it", () => {
    const r = parseClientConfig(goldenPayload());
    if (!r.ok) throw new Error("golden");
    const f = resolveFeatures(r.config);
    for (const id of FEATURE_IDS as readonly FeatureId[]) expect(f[id], id).toBe(goldenPayload().features[id]);
  });
});

describe("resolveDashboard", () => {
  it("defaults to every widget in the default order", () => {
    expect(resolveDashboard(null).visible).toHaveLength(7);
  });
  it("removes hidden widgets and follows the configured order", () => {
    const r = parseClientConfig(goldenPayload());
    if (!r.ok) throw new Error("golden");
    const d = resolveDashboard(r.config);
    expect(d.visible[0]).toBe("statusFlow");
    expect(d.visible).not.toContain("activityPulse");
    expect(d.visible).toHaveLength(6);
  });
});

describe("resolveNotice / pickText", () => {
  const withNotice = (expiresAt?: string) => {
    const p = plainPayload();
    p.ui.notice = { id: "n", severity: "warning", text: { en: "Hello", fr: "Bonjour", "pt-BR": "Olá" }, ...(expiresAt ? { expiresAt } : {}) };
    const r = parseClientConfig(p);
    if (!r.ok) throw new Error(r.reason);
    return r.config;
  };
  it("hides an expired notice and shows a live one", () => {
    const now = Date.parse("2026-12-07T12:00:00Z");
    expect(resolveNotice(withNotice("2026-12-01T00:00:00Z"), now)).toBeNull();
    expect(resolveNotice(withNotice("2026-12-31T00:00:00Z"), now)?.id).toBe("n");
    expect(resolveNotice(withNotice(), now)?.id).toBe("n");
    expect(resolveNotice(null, now)).toBeNull();
  });
  it("picks exact tag, then base language, then English", () => {
    const t = { en: "Hello", fr: "Bonjour", "pt-BR": "Olá" };
    expect(pickText(t, "pt-BR")).toBe("Olá");
    expect(pickText(t, "fr-CA")).toBe("Bonjour");
    expect(pickText(t, "ja")).toBe("Hello");
    expect(pickText(null, "en")).toBeNull();
  });
});

describe("resolveVersion", () => {
  it("is computed against THIS build's version, not whatever the cache was fetched for", () => {
    const r = parseClientConfig(goldenPayload());
    if (!r.ok) throw new Error("golden");
    expect(resolveVersion(r.config, "0.2.0").state).toBe("update_required");
    expect(resolveVersion(r.config, "0.4.0").state).toBe("ok"); // the user just updated: the cached policy no longer restricts
    expect(resolveVersion(r.config, null).state).toBe("unknown");
    expect(resolveVersion(null, "0.0.1").state).toBe("ok");
  });
});
