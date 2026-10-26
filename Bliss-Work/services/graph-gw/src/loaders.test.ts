import { describe, expect, it, vi } from "vitest";
import { MAX_USER_LOOKUP_ROWS } from "@taskboard/shared";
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

  it("rejects oversized role arrays before validating their elements", async () => {
    const upstream = {
      get: vi.fn(async () => [{ roles: [null, null, null] }]),
    };
    const loaders = createLoaders(
      { authBase: "http://auth.test" } as GatewayConfig,
      upstream as never,
      { authorization: "******", forwarded: {} },
    );

    const result = await loaders.usersById.load("00000000-0000-4000-8000-000000000001").catch((error: unknown) => error);

    expect(result).toMatchObject({
      message: "auth-svc returned too many user roles",
    });
  });

  it("accepts a full upstream batch at the requested row limit", async () => {
    const ids = Array.from(
      { length: MAX_USER_LOOKUP_ROWS },
      (_, index) => `00000000-0000-4000-8000-${index.toString(16).padStart(12, "0")}`,
    );
    const upstream = {
      get: vi.fn(async () =>
        ids.map((id) => ({
          id,
          orgId: "00000000-0000-4000-8000-000000000001",
          username: "user",
          displayName: "User",
          email: "user@example.test",
          roles: ["member"],
        })),
      ),
    };
    const loaders = createLoaders(
      { authBase: "http://auth.test" } as GatewayConfig,
      upstream as never,
      { authorization: "******", forwarded: {} },
    );

    await expect(loaders.usersById.loadMany(ids)).resolves.toHaveLength(MAX_USER_LOOKUP_ROWS);
    expect(upstream.get).toHaveBeenCalledOnce();
  });
});
