/**
 * Self-service account deletion (MSA-10): the two ApiClient methods and the error vocabulary the UI switches on.
 * Server: services/auth-svc/app/routes/account_deletion.py.
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { ACCOUNT_DELETION_CODES, ACCOUNT_DELETION_PHRASE, ApiClient, ApiError } from "./client";

const client = () => new ApiClient({ authBase: "http://auth.test", getToken: async () => "tok" } as never);
const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const stubFetch = (res: () => Response) => {
  const fetchStub = vi.fn(async () => res());
  vi.stubGlobal("fetch", fetchStub);
  return fetchStub;
};
afterEach(() => vi.unstubAllGlobals());

describe("accountDeletionPreflight", () => {
  it("GETs the preflight and parses blockers, MFA and the phrase", async () => {
    const f = stubFetch(() =>
      json(200, {
        canDelete: false,
        mfaRequired: true,
        confirmationPhrase: "DELETE MY ACCOUNT",
        blockers: [{ reason: "sole_member", orgId: "o1", orgName: "Acme" }],
      }),
    );
    const r = await client().accountDeletionPreflight();
    expect(r.canDelete).toBe(false);
    expect(r.blockers).toEqual([{ reason: "sole_member", orgId: "o1", orgName: "Acme" }]);
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://auth.test/auth/account/delete/preflight");
    expect(init.method ?? "GET").toBe("GET");
  });

  it("defaults the phrase and blockers when the server omits them", async () => {
    stubFetch(() => json(200, { canDelete: true, mfaRequired: false }));
    const r = await client().accountDeletionPreflight();
    expect(r).toEqual({ canDelete: true, mfaRequired: false, confirmationPhrase: ACCOUNT_DELETION_PHRASE, blockers: [] });
  });

  it("refuses a blocker reason the client does not know (rather than rendering a blank line)", async () => {
    stubFetch(() => json(200, { canDelete: false, mfaRequired: false, blockers: [{ reason: "new_reason", orgId: "o", orgName: "A" }] }));
    await expect(client().accountDeletionPreflight()).rejects.toBeInstanceOf(ApiError);
  });
});

describe("deleteAccount", () => {
  it("POSTs the credentials and phrase and resolves on 204", async () => {
    const f = stubFetch(() => new Response(null, { status: 204 }));
    await expect(
      client().deleteAccount({ password: "pw", totpCode: "123456", confirmation: ACCOUNT_DELETION_PHRASE }),
    ).resolves.toBeUndefined();
    const [url, init] = f.mock.calls[0] as unknown as [string, RequestInit];
    expect(url).toBe("http://auth.test/auth/account/delete");
    expect(init.method).toBe("POST");
    expect(JSON.parse(init.body as string)).toEqual({ password: "pw", totpCode: "123456", confirmation: "DELETE MY ACCOUNT" });
  });

  it("surfaces the server's own codes and a 409's blockers", async () => {
    stubFetch(() =>
      json(409, {
        error: {
          code: ACCOUNT_DELETION_CODES.blocked,
          message: "Transfer ownership first",
          requestId: "r",
          details: { reason: "owner_transfer_required", blockers: [{ reason: "owner_transfer_required", orgId: "o", orgName: "A" }] },
        },
      }),
    );
    const err = await client()
      .deleteAccount({ password: "pw", confirmation: ACCOUNT_DELETION_PHRASE })
      .catch((e: unknown) => e);
    expect(err).toBeInstanceOf(ApiError);
    expect((err as ApiError).status).toBe(409);
    expect((err as ApiError).domainCode).toBe("ACCOUNT_DELETION_BLOCKED");
    expect((err as ApiError).details?.blockers).toHaveLength(1);
  });
});
