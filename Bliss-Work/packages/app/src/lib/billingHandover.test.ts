import { describe, expect, it, vi } from "vitest";
import { HandoverRefused, startHandover } from "./billingHandover";

const AEIV = "https://aeivinternational.com";
const OK = `${AEIV}/billing/blisswork?session=v1.a.b`;
const deps = (url: string, origin = AEIV, extra: Record<string, unknown> = {}) => {
  const navigate = vi.fn();
  const openBillingHandover = vi.fn();
  return {
    navigate,
    openBillingHandover,
    d: {
      api: { subscriptionHandover: vi.fn().mockResolvedValue({ url, origin }) },
      config: extra.desktop ? { openBillingHandover } : {},
      navigate,
    },
  };
};

describe("startHandover", () => {
  it("web: navigates this tab to AEIV for the requested purpose", async () => {
    const x = deps(OK);
    await startHandover(x.d, "checkout");
    expect(x.d.api.subscriptionHandover).toHaveBeenCalledWith("checkout");
    expect(x.navigate).toHaveBeenCalledWith(OK);
  });
  it("add seats: passes the number of seats to ADD to the server and then follows the AEIV URL like any hand-over", async () => {
    const x = deps(OK);
    await startHandover(x.d, "add_seats", 5);
    expect(x.d.api.subscriptionHandover).toHaveBeenCalledWith("add_seats", 5);
    expect(x.navigate).toHaveBeenCalledWith(OK);
  });
  it("add seats: an off-origin URL is refused exactly like the other purposes", async () => {
    const x = deps("https://evil.example/billing?session=x", AEIV, { desktop: true });
    await expect(startHandover(x.d, "add_seats", 5)).rejects.toBeInstanceOf(HandoverRefused);
    expect(x.openBillingHandover).not.toHaveBeenCalled();
  });
  it("desktop: opens the SYSTEM browser through the narrow bridge, never navigates the app window", async () => {
    const x = deps(OK, AEIV, { desktop: true });
    await startHandover(x.d, "manage");
    expect(x.openBillingHandover).toHaveBeenCalledWith(OK);
    expect(x.navigate).not.toHaveBeenCalled();
  });
  it.each([
    ["another host", "https://evil.example/billing?session=x"],
    ["a look-alike host", "https://aeivinternational.com.evil.example/x"],
    ["plain http", "http://aeivinternational.com/x"],
    ["embedded credentials", "https://u:p@aeivinternational.com/x"],
    ["javascript:", "javascript:alert(1)"],
    ["garbage", "not a url"],
  ])("refuses %s even though our own server returned it", async (_n, url) => {
    const x = deps(url, AEIV, { desktop: true });
    await expect(startHandover(x.d, "checkout")).rejects.toBeInstanceOf(HandoverRefused);
    expect(x.navigate).not.toHaveBeenCalled();
    expect(x.openBillingHandover).not.toHaveBeenCalled();
  });
  it("refuses when the reported origin is not https", async () => {
    const x = deps("http://aeiv.test/x", "http://aeiv.test");
    await expect(startHandover(x.d, "checkout")).rejects.toBeInstanceOf(HandoverRefused);
  });
});
