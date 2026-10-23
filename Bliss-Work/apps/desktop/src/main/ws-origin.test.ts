import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { afterEach, describe, expect, it } from "vitest";
import { WebSocket as NodeWebSocket } from "ws";
import { DESKTOP_WS_ORIGIN, DesktopWebSocket } from "./ws-origin";

// Mirror of ws-gateway's desktopOriginRe (internal/server/server.go). If the
// gateway's policy changes, this pin must change with it.
const GATEWAY_DESKTOP_ORIGIN = /^(file:\/\/.*|app:\/\/.*|null)$/i;

let server: Server | undefined;

/** Starts a server that records the Origin header of the first upgrade. */
function listenForUpgrade(): Promise<{ url: string; origin: Promise<string | undefined> }> {
  return new Promise((resolve) => {
    let seen!: (o: string | undefined) => void;
    const origin = new Promise<string | undefined>((r) => (seen = r));
    server = createServer();
    server.on("upgrade", (req, socket) => {
      seen(req.headers.origin);
      socket.destroy();
    });
    server.listen(0, "127.0.0.1", () => {
      const { port } = server!.address() as AddressInfo;
      resolve({ url: `ws://127.0.0.1:${port}/ws`, origin });
    });
  });
}

afterEach(() => {
  server?.close();
  server = undefined;
});

describe("desktop WebSocket Origin", () => {
  it("the stock ws client sends NO Origin (the defect this class fixes)", async () => {
    const { url, origin } = await listenForUpgrade();
    new NodeWebSocket(url).on("error", () => {});
    expect(await origin).toBeUndefined();
  });

  it("DesktopWebSocket sends the desktop Origin when constructed the way WsClient does (url only)", async () => {
    const { url, origin } = await listenForUpgrade();
    new DesktopWebSocket(url).on("error", () => {});
    expect(await origin).toBe(DESKTOP_WS_ORIGIN);
  });

  it("the Origin it sends is one the gateway's desktop policy accepts", () => {
    expect(GATEWAY_DESKTOP_ORIGIN.test(DESKTOP_WS_ORIGIN)).toBe(true);
  });

  it("is not a catch-all: an arbitrary web origin does not match the desktop policy", () => {
    expect(GATEWAY_DESKTOP_ORIGIN.test("https://evil.example")).toBe(false);
    expect(GATEWAY_DESKTOP_ORIGIN.test("")).toBe(false);
  });
});
