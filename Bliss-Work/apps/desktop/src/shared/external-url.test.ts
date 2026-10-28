import { describe, expect, it } from "vitest";
import { safeExternalUrl } from "./external-url";

describe("safeExternalUrl", () => {
  it("allows an https URL and returns its re-serialized form", () => {
    expect(safeExternalUrl("https://example.com/path")).toBe("https://example.com/path");
  });

  it("rejects a plain-http URL", () => {
    expect(safeExternalUrl("http://example.com")).toBeNull();
  });

  it("rejects a non-string input", () => {
    expect(safeExternalUrl(123)).toBeNull();
    expect(safeExternalUrl(null)).toBeNull();
    expect(safeExternalUrl(undefined)).toBeNull();
  });

  it("rejects an empty string", () => {
    expect(safeExternalUrl("")).toBeNull();
  });

  it("rejects a URL longer than 2048 characters", () => {
    const long = `https://example.com/${"a".repeat(2048)}`;
    expect(safeExternalUrl(long)).toBeNull();
  });

  it("rejects a malformed URL", () => {
    expect(safeExternalUrl("not a url")).toBeNull();
  });

  it("rejects a non-https scheme, such as a Windows RCE-prone handler", () => {
    expect(safeExternalUrl("ms-msdt:whatever")).toBeNull();
  });

  it("rejects a file:// URL", () => {
    expect(safeExternalUrl("file:///etc/passwd")).toBeNull();
  });

  it("rejects a URL carrying embedded credentials", () => {
    expect(safeExternalUrl("https://user:pass@example.com")).toBeNull();
  });
});
