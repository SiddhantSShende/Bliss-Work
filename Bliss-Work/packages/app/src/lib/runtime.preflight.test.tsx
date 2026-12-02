import { render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { SessionDTO } from "@taskboard/shared";
import type { PlatformConfig } from "../platform";
import { useSession } from "../store/session";
import { RuntimeProvider, useRuntime } from "./runtime";

type Runtime = ReturnType<typeof useRuntime>;

/**
 * The expired-token burst: after a sleep/wake (or a throttled background tab) the
 * proactive refresh timer has not fired, so the in-memory token is dead. Requests
 * used to go out with it anyway — one console 401 and one server-side rejection
 * each — and only then refresh. The pre-flight in RuntimeProvider's getToken
 * renews first, so the server never sees the dead token.
 */
const USER: SessionDTO["user"] = {
  id: "0d0c1c0e-6a52-4d54-9d0b-3f6a3d3a7f11",
  orgId: "5b7f2a4e-7c26-4a35-8f0d-0e6f0a6f9c22",
  orgName: "Acme",
  username: "sam",
  displayName: "Sam",
  email: "sam@example.test",
  roles: ["member"],
  plan: "free",
  avatarUrl: null,
  mfaEnrolled: false,
  orgRequireMfaForAdmins: false,
  orgMfaGracePeriodEndsAt: null,
  themePrefs: null,
};

const config = {
  kind: "web",
  webBaseUrl: "https://app.example.test",
  authBase: "https://app.example.test/api/auth",
  taskBase: "https://app.example.test/api/tasks",
  notificationBase: "https://app.example.test/api/notifications",
  messagingBase: "https://app.example.test/api/messaging",
  telemetryBase: "https://app.example.test/api/telemetry",
  wsUrl: "wss://app.example.test/ws",
  router: "browser",
  persistToken: () => {},
  getRefreshToken: async () => null,
} as unknown as PlatformConfig;

let runtime: Runtime;
function Grab() {
  runtime = useRuntime();
  return null;
}

type Call = { url: string; auth: string | null };
let calls: Call[];

function stubFetch(apiStatuses: number[] = [200]) {
  let api = 0;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const headers = new Headers(init?.headers);
      calls.push({ url, auth: headers.get("authorization") });
      if (url.endsWith("/auth/refresh")) {
        return new Response(JSON.stringify({ accessToken: "fresh-token", expiresIn: 900, user: USER }), { status: 200 });
      }
      const status = apiStatuses[Math.min(api++, apiStatuses.length - 1)]!;
      return new Response(JSON.stringify({ enabled: true, idleThresholdSeconds: 300 }), { status });
    }),
  );
}

function mount() {
  render(
    <RuntimeProvider config={config}>
      <Grab />
    </RuntimeProvider>,
  );
}

beforeEach(() => {
  calls = [];
  vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
});
afterEach(() => {
  useSession.getState().clear();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("RuntimeProvider token pre-flight", () => {
  it("refreshes an already-expired token BEFORE the request, so the server never sees the dead one", async () => {
    stubFetch();
    useSession.getState().setSession({ user: USER, accessToken: "dead-token", expiresIn: 900 });
    useSession.setState({ expiresAt: Date.now() - 60_000 });
    mount();

    await runtime.api.trackingSettings();

    expect(calls.map((c) => c.url.replace("https://app.example.test", ""))).toEqual([
      "/api/auth/auth/refresh",
      "/api/telemetry/telemetry/settings",
    ]);
    expect(calls[1]!.auth).toBe("Bearer fresh-token");
    expect(calls.some((c) => c.auth === "Bearer dead-token")).toBe(false);
  });

  it("a burst of requests on an expired token shares ONE refresh", async () => {
    stubFetch();
    useSession.getState().setSession({ user: USER, accessToken: "dead-token", expiresIn: 900 });
    useSession.setState({ expiresAt: Date.now() - 60_000 });
    mount();

    await Promise.all([runtime.api.trackingSettings(), runtime.api.trackingSettings(), runtime.api.trackingSettings()]);

    expect(calls.filter((c) => c.url.endsWith("/auth/refresh"))).toHaveLength(1);
    expect(calls.filter((c) => c.auth === "Bearer fresh-token")).toHaveLength(3);
  });

  it("a live token costs no refresh and is sent as-is", async () => {
    stubFetch();
    useSession.getState().setSession({ user: USER, accessToken: "live-token", expiresIn: 900 });
    mount();

    await runtime.api.trackingSettings();

    expect(calls).toHaveLength(1);
    expect(calls[0]!.auth).toBe("Bearer live-token");
  });

  it("still falls back to the 401 replay when the server refuses a token the clock thought was live (revoked / authz changed)", async () => {
    stubFetch([401, 200]);
    useSession.getState().setSession({ user: USER, accessToken: "revoked-token", expiresIn: 900 });
    mount();

    await runtime.api.trackingSettings();

    expect(calls.map((c) => c.auth)).toEqual(["Bearer revoked-token", null, "Bearer fresh-token"]);
  });

  it("signed out: no refresh attempt and no bearer", async () => {
    stubFetch([401]);
    mount();

    await expect(runtime.api.trackingSettings()).rejects.toBeDefined();

    expect(calls.filter((c) => c.url.endsWith("/auth/refresh"))).toHaveLength(0);
    expect(calls[0]!.auth).toBeNull();
  });
});
