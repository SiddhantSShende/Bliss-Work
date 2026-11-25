import { describe, expect, it, vi } from "vitest";
import { HandoverRefused, startDonationHandover, startHandover } from "./billingHandover";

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

describe("startDonationHandover", () => {
  const DONATE = `${AEIV}/billing/blisswork/donate?session=v1.a.b`;
  const donationDeps = (url: string, origin = AEIV, desktop = false) => {
    const navigate = vi.fn();
    const openBillingHandover = vi.fn();
    return {
      navigate,
      openBillingHandover,
      d: {
        api: { donationHandover: vi.fn().mockResolvedValue({ url, origin }) },
        config: desktop ? { openBillingHandover } : {},
        navigate,
      },
    };
  };

  it("web: navigates this tab to AEIV's hosted donation page for the named donation", async () => {
    const x = donationDeps(DONATE);
    await startDonationHandover(x.d, "donation-1");
    expect(x.d.api.donationHandover).toHaveBeenCalledWith("donation-1");
    expect(x.navigate).toHaveBeenCalledWith(DONATE);
  });

  it("desktop: opens the SYSTEM browser through the narrow bridge, never the app window", async () => {
    const x = donationDeps(DONATE, AEIV, true);
    await startDonationHandover(x.d, "donation-1");
    expect(x.openBillingHandover).toHaveBeenCalledWith(DONATE);
    expect(x.navigate).not.toHaveBeenCalled();
  });

  it.each([
    ["another host", "https://evil.example/billing/blisswork/donate?session=x"],
    ["a look-alike host", "https://aeivinternational.com.evil.example/donate"],
    ["plain http", "http://aeivinternational.com/billing/blisswork/donate"],
    ["embedded credentials", "https://u:p@aeivinternational.com/donate"],
    ["javascript:", "javascript:alert(1)"],
    ["garbage", "not a url"],
  ])("refuses %s even though our own server returned it", async (_name, url) => {
    const x = donationDeps(url, AEIV, true);
    await expect(startDonationHandover(x.d, "donation-1")).rejects.toBeInstanceOf(HandoverRefused);
    expect(x.openBillingHandover).not.toHaveBeenCalled();
    expect(x.navigate).not.toHaveBeenCalled();
  });
});
