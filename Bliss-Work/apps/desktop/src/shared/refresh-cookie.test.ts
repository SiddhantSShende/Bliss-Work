import { describe, expect, it } from "vitest";
import { decodeMirror, encodeMirror, looksLikeRefreshToken, parseRefreshCookie, refreshTokenFromSetCookie } from "./refresh-cookie";

const TOKEN = "Kq3x9-_aBcD1eFgH2iJkL3mNoP4qRsT5uVwXyZ67890";
const APP = "https://app.blissworknetwork.com";
const OLD = "https://retired-origin.example.test";

describe("mirror envelope", () => {
  it("round-trips a token for the origin it was written for", () => {
    expect(decodeMirror(encodeMirror(APP, TOKEN), APP)).toBe(TOKEN);
  });

  it("treats a token minted for another origin as no mirror (an upgrade from a build that used a different API origin)", () => {
    expect(decodeMirror(encodeMirror(OLD, TOKEN), APP)).toBeNull();
  });

  it("still honours a legacy bare token, which has no origin to compare", () => {
    expect(decodeMirror(TOKEN, APP)).toBe(TOKEN);
    expect(decodeMirror(`${TOKEN}\n`, APP)).toBe(TOKEN);
  });

  it("rejects garbage, truncated JSON, an unknown version and a malformed token", () => {
    expect(decodeMirror("\u0001\u0002\ufffd\ufffd binary", APP)).toBeNull();
    expect(decodeMirror('{"v":1,"origin":"' + APP + '","tok', APP)).toBeNull();
    expect(decodeMirror(JSON.stringify({ v: 2, origin: APP, token: TOKEN }), APP)).toBeNull();
    expect(decodeMirror(JSON.stringify({ v: 1, origin: APP, token: "short" }), APP)).toBeNull();
    expect(decodeMirror("", APP)).toBeNull();
  });
});

describe("looksLikeRefreshToken", () => {
  it("accepts an auth-svc token (token_urlsafe(32))", () => {
    expect(looksLikeRefreshToken("Kq3x9-_aBcD1eFgH2iJkL3mNoP4qRsT5uVwXyZ67890")).toBe(true);
  });

  it("rejects an encrypted blob read back as UTF-8", () => {
    const blob = Buffer.from([0x76, 0x31, 0x30, 0x9f, 0x00, 0xff, 0xfe, 0x12, 0x80, 0x81, 0xc3, 0x28, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);
    expect(looksLikeRefreshToken(blob.toString("utf8"))).toBe(false);
  });

  it("rejects empty, whitespace-bearing and absurdly short values", () => {
    expect(looksLikeRefreshToken("")).toBe(false);
    expect(looksLikeRefreshToken("short")).toBe(false);
    expect(looksLikeRefreshToken("has space inside the token value 1234567890")).toBe(false);
  });
});

describe("parseRefreshCookie", () => {
  it("extracts the value from a full Set-Cookie line", () => {
    expect(parseRefreshCookie("refresh_token=abc123; Path=/; HttpOnly; SameSite=Lax")).toBe("abc123");
  });

  it("returns an empty string for the logout cookie (cleared value)", () => {
    expect(parseRefreshCookie("refresh_token=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT")).toBe("");
  });

  it("returns null for an unrelated cookie", () => {
    expect(parseRefreshCookie("session_id=xyz; Path=/")).toBeNull();
  });

  it("does not match a cookie name that merely contains refresh_token as a substring", () => {
    expect(parseRefreshCookie("my_refresh_token=stolen; Path=/")).toBeNull();
    expect(parseRefreshCookie("xrefresh_token=stolen; Path=/")).toBeNull();
  });

  it("decodes a percent-encoded value", () => {
    expect(parseRefreshCookie("refresh_token=a%2Fb%3Dc; Path=/")).toBe("a/b=c");
  });

  it("falls back to the raw value on a malformed percent-escape", () => {
    expect(parseRefreshCookie("refresh_token=a%; Path=/")).toBe("a%");
  });
});

describe("refreshTokenFromSetCookie", () => {
  it("returns undefined when there is no Set-Cookie header at all", () => {
    expect(refreshTokenFromSetCookie(undefined)).toBeUndefined();
  });

  it("returns undefined when no line mentions the refresh token (leave the mirror alone)", () => {
    expect(refreshTokenFromSetCookie(["session_id=xyz; Path=/"])).toBeUndefined();
  });

  it("returns the token from a single matching line", () => {
    expect(refreshTokenFromSetCookie(["refresh_token=new-token; Path=/; HttpOnly"])).toBe("new-token");
  });

  it("the last line mentioning the cookie wins, matching browser cookie-jar order", () => {
    expect(
      refreshTokenFromSetCookie([
        "refresh_token=first; Path=/",
        "session_id=xyz; Path=/",
        "refresh_token=second; Path=/",
      ]),
    ).toBe("second");
  });

  it("returns null for the clearing cookie, distinct from undefined", () => {
    expect(refreshTokenFromSetCookie(["refresh_token=; Path=/; Max-Age=0"])).toBeNull();
  });

  it("an unrelated line after the token does not erase the value already found", () => {
    expect(
      refreshTokenFromSetCookie(["refresh_token=keep-me; Path=/", "session_id=xyz; Path=/"]),
    ).toBe("keep-me");
  });
});
