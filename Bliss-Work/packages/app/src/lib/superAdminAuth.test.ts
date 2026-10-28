import { afterEach, describe, expect, it, vi } from "vitest";
import { checkSuperAdminSession } from "./superAdminAuth";

function jsonResponse(status: number, body: unknown) {
  return {
    ok: status >= 200 && status < 300,
    status,
    json: async () => body,
  } as Response;
}

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("checkSuperAdminSession", () => {
  it("returns the email for a valid session", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(200, { email: "admin@example.com" })));

    await expect(checkSuperAdminSession("http://auth.test", "token")).resolves.toEqual({
      status: "authenticated",
      email: "admin@example.com",
    });
  });

  it.each([401, 403])("treats HTTP %i as a definitively rejected session", async (status) => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(status, {})));

    await expect(checkSuperAdminSession("http://auth.test", "token")).resolves.toEqual({
      status: "unauthenticated",
    });
  });

  it("reports a 5xx as unavailable without claiming the token is invalid", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(503, {})));

    const result = await checkSuperAdminSession("http://auth.test", "token");

    expect(result.status).toBe("unavailable");
    expect(result.status === "unavailable" && result.message).toMatch(/503/);
  });

  it("reports a 200 with no email as an incomplete response", async () => {
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(200, { accessToken: "" })));

    const result = await checkSuperAdminSession("http://auth.test", "token");

    expect(result.status).toBe("unavailable");
    expect(result.status === "unavailable" && result.message).toMatch(/incomplete/i);
  });

  it("turns a never-settling request into a timeout error", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_input: RequestInfo | URL, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) => {
            init?.signal?.addEventListener("abort", () =>
              reject(new DOMException("aborted", "AbortError")),
            );
          }),
      ),
    );

    const result = await checkSuperAdminSession("http://auth.test", "token", { timeoutMs: 20 });

    expect(result.status).toBe("unavailable");
    expect(result.status === "unavailable" && result.message).toMatch(/did not respond in time/i);
  });

  it("reports a network failure as unavailable", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("failed to fetch")));

    const result = await checkSuperAdminSession("http://auth.test", "token");

    expect(result.status).toBe("unavailable");
    expect(result.status === "unavailable" && result.message).toMatch(/Unable to reach/i);
  });
});
