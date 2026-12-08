import { beforeEach, describe, expect, it } from "vitest";
import { useSession } from "../store/session";
import { deriveAuthPhase, getAuthPhase, markBootstrapped, resetAuthPhase, setAuthUnavailable, setRefreshing } from "./authPhase";

const flags = (o: Partial<{ bootstrapped: boolean; refreshing: boolean; unavailable: boolean }> = {}) => ({
  bootstrapped: true,
  refreshing: false,
  unavailable: false,
  ...o,
});

describe("deriveAuthPhase", () => {
  it.each([
    ["loading", flags({ bootstrapped: false }), "INITIALIZING"],
    ["loading", flags(), "INITIALIZING"], // bootstrapped flag set but the store has not decided
    ["anon", flags({ bootstrapped: false }), "INITIALIZING"],
    ["authed", flags(), "AUTHENTICATED"],
    ["authed", flags({ refreshing: true }), "REFRESHING"],
    ["anon", flags(), "UNAUTHENTICATED"],
    ["anon", flags({ refreshing: true }), "UNAUTHENTICATED"],
    // a 503 beats everything, signed in or not, started or not: it is not a verdict on the session
    ["authed", flags({ unavailable: true }), "TEMPORARILY_UNAVAILABLE"],
    ["loading", flags({ bootstrapped: false, unavailable: true }), "TEMPORARILY_UNAVAILABLE"],
    ["anon", flags({ unavailable: true }), "TEMPORARILY_UNAVAILABLE"],
  ] as const)("%s + %j -> %s", (status, f, expected) => {
    expect(deriveAuthPhase(status, f)).toBe(expected);
  });
});

describe("the live store", () => {
  beforeEach(() => {
    resetAuthPhase();
    useSession.setState({ status: "loading", user: null, accessToken: null, expiresAt: null });
  });

  it("walks INITIALIZING -> UNAUTHENTICATED, and never reports UNAUTHENTICATED for an outage", () => {
    expect(getAuthPhase()).toBe("INITIALIZING");
    setAuthUnavailable(true);
    useSession.getState().clear();
    expect(getAuthPhase()).toBe("TEMPORARILY_UNAVAILABLE");
    setAuthUnavailable(false);
    markBootstrapped();
    expect(getAuthPhase()).toBe("UNAUTHENTICATED");
  });

  it("a refresh in flight on a live session is REFRESHING, not signed out", () => {
    markBootstrapped();
    useSession.getState().clear();
    useSession.setState({ status: "authed" });
    setRefreshing(true);
    expect(getAuthPhase()).toBe("REFRESHING");
    setRefreshing(false);
    expect(getAuthPhase()).toBe("AUTHENTICATED");
  });
});
