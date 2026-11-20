import { describe, expect, it } from "vitest";
import { resolveHttpBase, resolveWsUrl } from "./resolveBase";

const https = { origin: "https://app.blissworknetwork.com", protocol: "https:", host: "app.blissworknetwork.com" };
const other = { origin: "https://communication.rnrtechs.com", protocol: "https:", host: "communication.rnrtechs.com" };
const dev = { origin: "http://localhost:5173", protocol: "http:", host: "localhost:5173" };

describe("resolveHttpBase", () => {
  it("resolves an origin-relative path against the serving origin", () => {
    expect(resolveHttpBase("/api/auth", https)).toBe("https://app.blissworknetwork.com/api/auth");
    expect(resolveHttpBase("/api/auth", other)).toBe("https://communication.rnrtechs.com/api/auth");
  });

  it("gives the same bundle a different base on each domain", () => {
    expect(resolveHttpBase("/api/tasks", https)).not.toBe(resolveHttpBase("/api/tasks", other));
  });

  it("drops a trailing slash so callers can append paths", () => {
    expect(resolveHttpBase("/api/auth/", https)).toBe("https://app.blissworknetwork.com/api/auth");
  });

  it("resolves '/' to the bare origin (the GraphQL base appends /graphql itself)", () => {
    expect(resolveHttpBase("/", https)).toBe("https://app.blissworknetwork.com");
  });

  it("passes absolute URLs, empty and undefined through untouched", () => {
    expect(resolveHttpBase("http://localhost:8001", https)).toBe("http://localhost:8001");
    expect(resolveHttpBase("https://api.example.com/x", https)).toBe("https://api.example.com/x");
    expect(resolveHttpBase("", https)).toBe("");
    expect(resolveHttpBase(undefined, https)).toBeUndefined();
  });

  it("does not treat a protocol-relative URL as origin-relative", () => {
    expect(resolveHttpBase("//evil.example.com/x", https)).toBe("//evil.example.com/x");
  });
});

describe("resolveWsUrl", () => {
  it("uses wss on https pages and the page host", () => {
    expect(resolveWsUrl("/ws", https)).toBe("wss://app.blissworknetwork.com/ws");
    expect(resolveWsUrl("/ws", other)).toBe("wss://communication.rnrtechs.com/ws");
  });

  it("uses ws on http pages (dev) and keeps the port", () => {
    expect(resolveWsUrl("/ws", dev)).toBe("ws://localhost:5173/ws");
  });

  it("passes absolute ws URLs through", () => {
    expect(resolveWsUrl("ws://localhost:8090/ws", https)).toBe("ws://localhost:8090/ws");
    expect(resolveWsUrl(undefined, https)).toBeUndefined();
  });
});
