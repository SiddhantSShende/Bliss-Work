/**
 * Guards for the public legal text and the constants the apps link to
 * (MSA-07/09/10/11/12/14/16). The documents in docs/legal/ are the reviewed
 * source for the website pages; these checks pin the claims that were wrong
 * or missing in the audited version so they cannot silently regress.
 */
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { LEGAL_URLS, SUPPORT_EMAIL, SUPPORT_MAILTO } from "./legal";

const doc = (name: string) =>
  readFileSync(fileURLToPath(new URL(`../../../docs/legal/${name}`, import.meta.url)), "utf8");
const privacy = doc("BlissWork-Privacy-Policy.txt");
const terms = doc("BlissWork-Terms-of-Service.txt");
const dpa = doc("BlissWork-DPA.txt");

describe("legal constants", () => {
  it("point the legal links at the canonical application host (SUPPORT_EMAIL is unchanged)", () => {
    expect(LEGAL_URLS.privacyPolicy).toBe("https://app.blissworknetwork.com/privacy");
    expect(LEGAL_URLS.termsOfService).toBe("https://app.blissworknetwork.com/terms");
    expect(SUPPORT_EMAIL).toBe("siddhant.shende@consultrnr.com");
    expect(SUPPORT_MAILTO).toBe(`mailto:${SUPPORT_EMAIL}`);
  });
});

describe("privacy policy", () => {
  it("discloses the Windows foreground-application and idle capture, its limits, retention and controls", () => {
    for (const phrase of [
      "executable file name",
      "idle",
      "about every three seconds",
      "Window titles",
      "keystrokes",
      "Your activity",
      "Who decides",
      "90 days",
      "no automatic end date",
    ]) {
      expect(privacy).toContain(phrase);
    }
  });

  it("covers the other collected data and the real processors", () => {
    for (const phrase of ["Screenshot attempts", "file is opened or downloaded", "push-notification token", "Geoapify", "MapTiler", "STUN", "Firebase Cloud Messaging"]) {
      expect(privacy).toContain(phrase);
    }
  });

  it("describes self-service account deletion and does not promise a self-service export", () => {
    expect(privacy).toContain('Delete my account');
    expect(privacy).toContain("anonymised immediately");
    expect(privacy).toContain("Deleted user");
    expect(privacy).toContain("not yet a self-service download");
  });

  it.each([
    ["privacy", () => privacy],
    ["terms", () => terms],
    ["dpa", () => dpa],
  ])("%s no longer claims Microsoft Store as merchant of record or Stripe/Paddle", (_n, get) => {
    expect(get()).not.toMatch(/merchant of record|Stripe|Paddle/i);
  });
});

describe("terms of service", () => {
  it("describes AEIV's billing website as the seller, outside the app and the Store, and makes no GRC claim", () => {
    expect(terms).toContain("sold and billed by AEIV Global");
    expect(terms).toContain("not through the Microsoft");
    expect(terms).not.toMatch(/\bGRC\b/);
  });
});

describe("DPA Annex III", () => {
  it("lists the sub-processors actually in code", () => {
    const annex = dpa.slice(dpa.indexOf("ANNEX III"));
    for (const phrase of ["Geoapify", "MapTiler", "STUN", "Firebase Cloud Messaging", "billing website"]) {
      expect(annex).toContain(phrase);
    }
  });
});
