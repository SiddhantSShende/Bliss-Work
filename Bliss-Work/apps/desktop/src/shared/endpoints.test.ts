import { describe, expect, it } from "vitest";
import { DEV_ENDPOINTS, PROD_ENDPOINTS, resolveEndpoints, resolveEndpointsFromEnv } from "./endpoints";

describe("resolveEndpoints", () => {
  it("returns the prod defaults when isProd is true and no overrides are given", () => {
    expect(resolveEndpoints(true)).toEqual(PROD_ENDPOINTS);
  });

  it("returns the dev defaults when isProd is false and no overrides are given", () => {
    expect(resolveEndpoints(false)).toEqual(DEV_ENDPOINTS);
  });

  it("overrides a single key while leaving the rest at their default", () => {
    const result = resolveEndpoints(false, { taskBase: "http://localhost:9999" });
    expect(result.taskBase).toBe("http://localhost:9999");
    expect(result.authBase).toBe(DEV_ENDPOINTS.authBase);
  });

  it("falls through to the default when an override value is empty", () => {
    const result = resolveEndpoints(true, { authBase: "" });
    expect(result.authBase).toBe(PROD_ENDPOINTS.authBase);
  });

  it("falls through to the default when an override value is undefined", () => {
    const result = resolveEndpoints(true, { authBase: undefined });
    expect(result.authBase).toBe(PROD_ENDPOINTS.authBase);
  });
});

describe("resolveEndpointsFromEnv", () => {
  it("requires every key to be named, and behaves like resolveEndpoints once they are", () => {
    const overrides: Record<keyof typeof DEV_ENDPOINTS, string | undefined> = {
      authBase: undefined,
      taskBase: undefined,
      notificationBase: undefined,
      messagingBase: undefined,
      telemetryBase: "http://localhost:4242",
      stickyBase: undefined,
      integrationsBase: undefined,
      wsUrl: undefined,
    };
    const result = resolveEndpointsFromEnv(false, overrides);
    expect(result.telemetryBase).toBe("http://localhost:4242");
    expect(result.authBase).toBe(DEV_ENDPOINTS.authBase);
  });
});
