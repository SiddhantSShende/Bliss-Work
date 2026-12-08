import { describe, expect, it } from "vitest";
import { AdminApiError } from "./api";
import { documentFromDraft, draftFromDocument, moveWidget, readProblem, withKill, type Catalogue } from "./featureControlModel";

const cat: Catalogue = {
  schemaVersion: 1,
  platforms: ["desktop"],
  features: [
    { id: "module.mail", kind: "module", description: "", default: true, failClosed: false, parent: null, platforms: ["desktop"], wiredIn: true },
    { id: "feature.mail.external", kind: "feature", description: "", default: true, failClosed: false, parent: "module.mail", platforms: ["desktop"], wiredIn: true },
  ],
  dashboardWidgets: ["kpis", "statusFlow", "activityPulse"],
  limits: { ttlSeconds: [300, 86400], maxStaleSeconds: [3600, 2592000], noticeSeverities: ["info", "warning"], enforcementModes: ["notify", "restrict"] },
};

describe("draft <-> document", () => {
  it("an empty scope round-trips to a minimal document (no noise)", () => {
    expect(documentFromDraft(draftFromDocument(null, cat), "global", cat)).toEqual({ schemaVersion: 1 });
    expect(documentFromDraft(draftFromDocument(null, cat), "organization", cat)).toEqual({ schemaVersion: 1 });
  });

  it("round-trips a full global document", () => {
    const doc = {
      schemaVersion: 1,
      features: { "module.mail": { enabled: false }, "feature.mail.external": { enabled: true } },
      killSwitches: ["module.mail"],
      desktop: { recommendedVersion: "0.4.0", minimumSupportedVersion: "0.3.0", enforcement: "restrict" as const, storeUrl: "https://apps.microsoft.com/detail/x", message: { en: "Update", fr: "Mettre à jour" } },
      refresh: { ttlSeconds: 600, maxStaleSeconds: 86400 },
      ui: {
        dashboardWidgets: { order: ["statusFlow", "kpis", "activityPulse"], hidden: ["activityPulse"] },
        notice: { id: "n1", severity: "warning" as const, text: { en: "Maintenance", de: "Wartung" }, expiresAt: "2026-12-31T00:00:00Z" },
      },
    };
    expect(documentFromDraft(draftFromDocument(doc, cat), "global", cat, doc)).toEqual(doc);
  });

  it("organisation scope never emits global-only sections, even if the draft has values", () => {
    const d = { ...draftFromDocument(null, cat), minimumSupportedVersion: "9.9.9", enforcement: "restrict" as const, ttlSeconds: "600" };
    const doc = documentFromDraft(d, "organization", cat);
    expect(doc.desktop).toBeUndefined();
    expect(doc.refresh).toBeUndefined();
  });

  it("'inherit' omits the feature; on/off write explicit booleans", () => {
    const d = draftFromDocument(null, cat);
    d.features["module.mail"] = "off";
    d.features["feature.mail.external"] = "inherit";
    expect(documentFromDraft(d, "global", cat).features).toEqual({ "module.mail": { enabled: false } });
  });

  it("keeps other-locale text that already exists on the server when English is edited", () => {
    const base = { schemaVersion: 1, ui: { notice: { id: "n", severity: "info" as const, text: { en: "a", fr: "b" } } } };
    const d = { ...draftFromDocument(base, cat), noticeText: "changed" };
    expect(documentFromDraft(d, "global", cat, base).ui?.notice?.text).toEqual({ en: "changed", fr: "b" });
  });

  it("ignores widget ids not in the catalogue and appends missing ones", () => {
    const d = draftFromDocument({ schemaVersion: 1, ui: { dashboardWidgets: { order: ["ghost", "statusFlow"] } } }, cat);
    expect(d.widgetOrder).toEqual(["statusFlow", "kpis", "activityPulse"]);
  });
});

describe("helpers", () => {
  it("withKill adds, dedupes, removes", () => {
    let d = draftFromDocument(null, cat);
    d = withKill(withKill(d, "module.mail", true), "module.mail", true);
    expect(d.killSwitches).toEqual(["module.mail"]);
    expect(withKill(d, "module.mail", false).killSwitches).toEqual([]);
  });
  it("moveWidget swaps within bounds and is a no-op at the edges", () => {
    expect(moveWidget(["a", "b", "c"], "b", -1)).toEqual(["b", "a", "c"]);
    expect(moveWidget(["a", "b", "c"], "a", -1)).toEqual(["a", "b", "c"]);
    expect(moveWidget(["a", "b", "c"], "c", 1)).toEqual(["a", "b", "c"]);
    expect(moveWidget(["a", "b"], "zz", 1)).toEqual(["a", "b"]);
  });
});

describe("readProblem", () => {
  it("reads structured 422/409 bodies", () => {
    const v = readProblem(new AdminApiError(422, "x", { detail: { code: "invalid_configuration", message: "rejected", errors: [{ path: "features.x", message: "unregistered" }] } }));
    expect(v).toMatchObject({ status: 422, code: "invalid_configuration", errors: [{ path: "features.x", message: "unregistered" }] });
    const c = readProblem(new AdminApiError(409, "x", { detail: { code: "confirmation_required", message: "m", highImpact: ["module disabled: module.mail (global)"] } }));
    expect(c.highImpact).toHaveLength(1);
    const s = readProblem(new AdminApiError(409, "x", { detail: { code: "stale_base_version", message: "m", currentVersion: 7 } }));
    expect(s.currentVersion).toBe(7);
  });
  it("copes with string details, empty bodies and non-API errors", () => {
    expect(readProblem(new AdminApiError(404, "organization not found", { detail: "organization not found" }))).toMatchObject({ status: 404, code: null, message: "organization not found" });
    expect(readProblem(new AdminApiError(500, "boom"))).toMatchObject({ status: 500, errors: [] });
    expect(readProblem(new Error("net"))).toMatchObject({ status: 0, message: "net" });
    expect(readProblem("weird")).toMatchObject({ status: 0 });
  });
});

import { invalidRuntimes, parseRuntimeList, withPlatformKill } from "./featureControlModel";

const mobileCat: Catalogue = {
  ...cat,
  platforms: ["desktop", "android", "ios"],
  features: [
    { id: "module.mail", kind: "module", description: "", default: true, failClosed: false, parent: null, platforms: ["desktop", "android", "ios"], wiredIn: true, wiredInMobile: true },
    { id: "feature.mail.external", kind: "feature", description: "", default: true, failClosed: false, parent: "module.mail", platforms: ["desktop"], wiredIn: true, wiredInMobile: false },
  ],
};

describe("mobile platforms in the draft <-> document model", () => {
  it("a desktop-only document is byte-for-byte unchanged by the mobile fields (no new keys appear)", () => {
    const doc = { schemaVersion: 1, features: { "module.mail": { enabled: false } }, desktop: { minimumSupportedVersion: "0.3.0" } };
    expect(documentFromDraft(draftFromDocument(doc, mobileCat), "global", mobileCat, doc)).toEqual(doc);
    expect(documentFromDraft(draftFromDocument(null, mobileCat), "global", mobileCat)).toEqual({ schemaVersion: 1 });
  });

  it("round-trips platform layers, mobile policies, runtime lists and notice targeting", () => {
    const doc = {
      schemaVersion: 1,
      features: { "module.mail": { enabled: true } },
      platforms: { android: { features: { "module.mail": { enabled: false } }, killSwitches: ["module.mail"] }, ios: { features: { "module.mail": { enabled: true } } } },
      mobile: {
        android: { recommendedVersion: "1.4.0", minimumSupportedVersion: "1.3.0", enforcement: "restrict" as const, storeUrl: "https://play.google.com/store/apps/details?id=x", message: { en: "Update", fr: "MAJ" }, supportedRuntimeVersions: ["1", "2"] },
        ios: { minimumSupportedVersion: "1.1.0" },
      },
      ui: { notice: { id: "n1", severity: "info" as const, text: { en: "Hi" }, platforms: ["android"] } },
    };
    expect(documentFromDraft(draftFromDocument(doc, mobileCat), "global", mobileCat, doc)).toEqual(doc);
  });

  it("offers a platform setting only for features registered for that platform", () => {
    const d = draftFromDocument(null, mobileCat);
    expect(Object.keys(d.platformFeatures.android)).toEqual(["module.mail"]); // feature.mail.external is desktop-only
    expect(Object.keys(d.platformFeatures.ios)).toEqual(["module.mail"]);
  });

  it("organisation scope emits platform layers but never the global-only mobile policy", () => {
    const d = draftFromDocument(null, mobileCat);
    d.platformFeatures.ios["module.mail"] = "off";
    d.mobilePolicy.ios.minimumSupportedVersion = "9.0.0";
    d.mobilePolicy.ios.enforcement = "restrict";
    const doc = documentFromDraft(d, "organization", mobileCat);
    expect(doc.platforms).toEqual({ ios: { features: { "module.mail": { enabled: false } } } });
    expect(doc.mobile).toBeUndefined();
    expect(doc.desktop).toBeUndefined();
  });

  it("an android kill switch never leaks into ios or the shared list", () => {
    const d = withPlatformKill(draftFromDocument(null, mobileCat), "android", "module.mail", true);
    const doc = documentFromDraft(d, "global", mobileCat);
    expect(doc.platforms).toEqual({ android: { killSwitches: ["module.mail"] } });
    expect(doc.killSwitches).toBeUndefined();
    expect(withPlatformKill(d, "android", "module.mail", false).platformKills.android).toEqual([]);
  });

  it("keeps other-locale update text already stored for a mobile policy", () => {
    const base = { schemaVersion: 1, mobile: { ios: { message: { en: "a", de: "b" } } } };
    const d = draftFromDocument(base, mobileCat);
    d.mobilePolicy.ios.messageEn = "changed";
    expect(documentFromDraft(d, "global", mobileCat, base).mobile?.ios?.message).toEqual({ en: "changed", de: "b" });
  });

  it("splits runtime lists and flags values the server would reject", () => {
    expect(parseRuntimeList("1, 2  3;2")).toEqual(["1", "2", "3"]);
    expect(parseRuntimeList("")).toEqual([]);
    expect(invalidRuntimes("1, ok-2, bad value!, -x, " + "a".repeat(41))).toEqual(["value!", "-x", "a".repeat(41)]);
  });
});
