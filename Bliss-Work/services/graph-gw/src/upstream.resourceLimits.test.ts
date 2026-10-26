import { describe, expect, it, vi } from "vitest";
import type { GatewayConfig } from "./config.js";
import { Upstream } from "./upstream.js";

const config = {
  upstreamTimeoutMs: 1_000,
  breakerThreshold: 3,
  breakerResetMs: 100,
} as GatewayConfig;

describe("bounded upstream responses", () => {
  it("accepts a payload exactly at the byte limit", async () => {
    const fetchImpl = vi.fn<typeof fetch>(async () => new Response(`null${" ".repeat(1_020)}`));
    const upstream = new Upstream(config, { fetchImpl });

    await expect(
      upstream.get(
        "auth-svc",
        "http://auth.test",
        "/auth/users",
        { authorization: "******", forwarded: {} },
        { maxResponseBytes: 1_024 },
      ),
    ).resolves.toBeNull();
  });

  it("rejects an oversized malformed payload before JSON parsing", async () => {
    const fetchImpl = vi.fn<typeof fetch>(
      async () => new Response("[".padEnd(1_025, "x")),
    );
    const upstream = new Upstream(config, { fetchImpl });

    await expect(
      upstream.get(
        "auth-svc",
        "http://auth.test",
        "/auth/users",
        { authorization: "Bearer test", forwarded: {} },
        { maxResponseBytes: 1_024 },
      ),
    ).rejects.toMatchObject({
      message: "auth-svc response exceeded size limit",
    });
  });

  it("cancels a response rejected from its oversized Content-Length", async () => {
    const cancel = vi.fn();
    const fetchImpl = vi.fn<typeof fetch>(
      async () => new Response(new ReadableStream<Uint8Array>({ cancel }), {
        headers: { "content-length": "1025" },
      }),
    );
    const upstream = new Upstream(config, { fetchImpl });

    await expect(
      upstream.get(
        "auth-svc",
        "http://auth.test",
        "/auth/users",
        { authorization: "******", forwarded: {} },
        { maxResponseBytes: 1_024 },
      ),
    ).rejects.toMatchObject({
      message: "auth-svc response exceeded size limit",
    });
    expect(cancel).toHaveBeenCalledOnce();
  });
});
