import { describe, expect, it, vi } from "vitest";
import type { GatewayConfig } from "./config.js";
import { createLoaders } from "./loaders.js";

describe("user loader response limits", () => {
  it("rejects more rows than requested before validating array elements", async () => {
    const upstream = {
      get: vi.fn(async () => Array.from({ length: 2 }, () => null)),
    };
    const loaders = createLoaders(
      { authBase: "http://auth.test" } as GatewayConfig,
      upstream as never,
      { authorization: "Bearer test", forwarded: {} },
    );

    const result = await loaders.usersById.load("00000000-0000-4000-8000-000000000001").catch((error: unknown) => error);

    expect(result).toMatchObject({
      message: "auth-svc returned more users than requested",
    });
    expect(upstream.get).toHaveBeenCalledWith(
      "auth-svc",
      "http://auth.test",
      "/auth/users?ids=00000000-0000-4000-8000-000000000001",
      { authorization: "Bearer test", forwarded: {} },
      { maxResponseBytes: expect.any(Number) },
    );
  });
});
