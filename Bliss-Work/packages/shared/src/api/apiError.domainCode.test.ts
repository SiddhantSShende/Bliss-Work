import { describe, expect, it } from "vitest";
import { ApiError } from "./client";

const res = (status: number, error: Record<string, unknown>) =>
  new Response(JSON.stringify({ error }), { status, headers: { "content-type": "application/json" } });

describe("ApiError.domainCode", () => {
  it("surfaces a service's own code that is outside the platform vocabulary", async () => {
    const e = await ApiError.fromResponse(
      res(409, { code: "OWNER_TRANSFER_REQUIRED", message: "transfer first", requestId: "r", details: { transferPath: "/x" } }),
    );
    expect(e.domainCode).toBe("OWNER_TRANSFER_REQUIRED");
    expect(e.code).toBe("conflict"); // status-derived default, unchanged
    expect(e.details).toEqual({ transferPath: "/x" });
  });

  it("leaves domainCode unset for platform codes", async () => {
    const e = await ApiError.fromResponse(res(404, { code: "not_found", message: "no", requestId: "r" }));
    expect(e.domainCode).toBeUndefined();
    expect(e.code).toBe("not_found");
  });
});
