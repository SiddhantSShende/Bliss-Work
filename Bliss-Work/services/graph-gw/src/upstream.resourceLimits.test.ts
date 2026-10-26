import { describe, expect, it, vi } from "vitest";
import type { GatewayConfig } from "./config.js";
import { Upstream } from "./upstream.js";

const config = {
  upstreamTimeoutMs: 1_000,
  breakerThreshold: 3,
  breakerResetMs: 100,
} as GatewayConfig;

describe("bounded upstream responses", () => {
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
});
