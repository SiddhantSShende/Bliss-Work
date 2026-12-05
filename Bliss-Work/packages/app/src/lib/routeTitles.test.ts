import { describe, expect, it } from "vitest";
import i18n from "../i18n";
import { ALL_TITLE_KEYS, composeTitle, titleKeyForPath } from "./routeTitles";

const id = (p: string) => titleKeyForPath(p);

describe("titleKeyForPath", () => {
  it.each([
    ["/login", "auth", "login.signIn"],
    ["/onboarding", "auth", "onboarding.title"],
    ["/forgot-password", "auth", "forgotPassword.title"],
    ["/reset-password", "auth", "resetPassword.title"],
    ["/verify-email", "auth", "verifyEmail.confirm.title"],
    ["/mfa-challenge", "auth", "mfaChallenge.challenge.title"],
    ["/join", "meetings", "handoff.title"],
    ["/app/analytics", "shell", "nav.analytics"],
    ["/app/mail", "shell", "nav.mail"],
    ["/app/meetings", "shell", "nav.meetings"],
    ["/app/chats", "shell", "nav.chats"],
    ["/app/channels", "shell", "nav.channels"],
    ["/app/members", "shell", "nav.members"],
    ["/app/tasks/allocated", "shell", "nav.tasks"],
    ["/app/search", "shell", "search.title"],
    ["/app/profile", "account", "profile.header.title"],
    ["/app/org", "org", "orgPage.header.title"],
    ["/app/settings", "settings", "header.title"],
    ["/app/settings/billing", "subscription", "title"],
    ["/app/settings/security", "account", "mfaSettings.header.title"],
  ])("%s → %s:%s", (path, ns, key) => {
    expect(id(path)).toEqual({ ns, key });
  });

  it("titles an id-bearing route by its SECTION and never reads the id", () => {
    const secret = "11111111-2222-3333-4444-555555555555";
    for (const [path, section] of [
      [`/app/channels/${secret}`, "nav.channels"],
      [`/app/members/${secret}`, "nav.members"],
      [`/app/tasks/projects/${secret}`, "nav.tasks"],
      [`/app/mail/message/${secret}`, "nav.mail"],
      [`/app/meetings/${secret}`, "nav.meetings"],
      [`/app/chats/${secret}`, "nav.chats"],
      [`/app/analytics/projects/${secret}`, "nav.analytics"],
    ] as const) {
      const ref = id(path);
      expect(ref?.key, path).toBe(section);
      expect(JSON.stringify(ref)).not.toContain(secret);
    }
  });

  it("returns only static catalog keys — nothing from the URL ever appears in a result", () => {
    for (const p of ["/login", "/join", "/app/settings", "/app/channels/some-private-channel-id"]) {
      const ref = titleKeyForPath(p)!;
      expect(Object.keys(ref).sort()).toEqual(["key", "ns"]);
      expect(ALL_TITLE_KEYS).toContainEqual(ref);
    }
  });

  it("tolerates a trailing slash", () => {
    expect(id("/login/")).toEqual(id("/login"));
    expect(id("/app/settings/")).toEqual(id("/app/settings"));
  });

  it("has no opinion on routes that own their title or are not user-facing", () => {
    expect(id("/call/abc")).toBeNull();
    expect(id("/admin/login")).toBeNull();
    expect(id("/admin/dashboard/orgs")).toBeNull();
    expect(id("/app/operator/pricing")).toBeNull();
    expect(id("/app")).toBeNull();
    expect(id("/")).toBeNull();
    expect(id("/definitely-not-a-route")).toBeNull();
  });

  it("does not resolve object-prototype names as routes", () => {
    for (const p of ["/app/constructor", "/app/__proto__", "/app/toString", "/app/settings/constructor", "/app/hasOwnProperty"]) {
      const ref = titleKeyForPath(p);
      // settings/<junk> is still the Settings page; every other junk segment is null.
      if (p.startsWith("/app/settings/")) expect(ref).toEqual({ ns: "settings", key: "header.title" });
      else expect(ref, p).toBeNull();
    }
  });
});

describe("composeTitle", () => {
  it("uses the same `title · brand` shape as the call window", () => {
    expect(composeTitle("Settings")).toBe("Settings · BlissWork");
  });
});

describe("every title key exists in the English catalog", () => {
  it.each(ALL_TITLE_KEYS.map((r) => `${r.ns}:${r.key}`))("%s", (full) => {
    const text = i18n.getFixedT("en")(full);
    expect(text).not.toBe(full); // i18next echoes the key when it is missing
    expect(text.length).toBeGreaterThan(0);
    // A title is a label, not a template — a placeholder would render raw.
    expect(text).not.toMatch(/\{\{/);
  });
});
