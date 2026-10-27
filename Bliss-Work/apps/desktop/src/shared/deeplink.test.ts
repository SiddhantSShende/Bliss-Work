import { describe, expect, it } from "vitest";
import { findDeepLink, parseDeepLink } from "./deeplink";

describe("parseDeepLink", () => {
  it("parses a meeting join link, keyed on host", () => {
    expect(parseDeepLink("taskboard://join?t=abc123")).toEqual({ kind: "meeting", token: "abc123" });
  });

  it("parses an invite link, keyed on the token param", () => {
    expect(parseDeepLink("taskboard://invite?token=xyz789")).toEqual({ kind: "invite", token: "xyz789" });
  });

  it("returns null for a join link with no t param", () => {
    expect(parseDeepLink("taskboard://join")).toBeNull();
  });

  it("returns null for a non-join host with no token param", () => {
    expect(parseDeepLink("taskboard://whatever")).toBeNull();
  });

  it("returns null for a scheme other than taskboard:, even one carrying a token", () => {
    expect(parseDeepLink("https://evil.example?token=xyz789")).toBeNull();
  });

  it("returns null for a malformed URL", () => {
    expect(parseDeepLink("not a url")).toBeNull();
  });

  it("returns null for undefined or null input", () => {
    expect(parseDeepLink(undefined)).toBeNull();
    expect(parseDeepLink(null)).toBeNull();
  });

  it("returns null for an empty string", () => {
    expect(parseDeepLink("")).toBeNull();
  });
});

describe("findDeepLink", () => {
  it("finds the taskboard:// entry among unrelated argv", () => {
    expect(findDeepLink(["/usr/bin/app", "--flag", "taskboard://join?t=abc"])).toBe("taskboard://join?t=abc");
  });

  it("returns undefined when no entry matches", () => {
    expect(findDeepLink(["/usr/bin/app", "--flag"])).toBeUndefined();
  });

  it("returns undefined for an empty argv", () => {
    expect(findDeepLink([])).toBeUndefined();
  });
});
