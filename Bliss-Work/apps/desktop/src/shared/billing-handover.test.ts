import { describe, expect, it } from "vitest";
import { billingHandoverUrl, DEFAULT_AEIV_BILLING_ORIGIN } from "./billing-handover";

const OK = "https://aeivinternational.com/billing/blisswork?session=v1.abc.def";

describe("billingHandoverUrl", () => {
  it("accepts AEIV's checkout and manage URLs", () => {
    expect(billingHandoverUrl(OK)).toBe(OK);
    expect(billingHandoverUrl("https://aeivinternational.com/billing/blisswork/manage?session=x")).not.toBeNull();
    // The hosted DONATION page uses the same channel: still AEIV's origin only, never any other host.
    const donate = "https://aeivinternational.com/billing/blisswork/donate?session=v1.abc.def";
    expect(billingHandoverUrl(donate)).toBe(donate);
    expect(billingHandoverUrl("https://checkout.razorpay.com/donate?session=x")).toBeNull();
    expect(DEFAULT_AEIV_BILLING_ORIGIN).toBe("https://aeivinternational.com");
  });

  it.each([
    ["another https host", "https://evil.example/billing/blisswork?session=x"],
    ["a look-alike subdomain", "https://aeivinternational.com.evil.example/x"],
    ["a userinfo trick", "https://aeivinternational.com@evil.example/x"],
    ["a different subdomain", "https://www.aeivinternational.com/x"],
    ["plain http", "http://aeivinternational.com/x"],
    ["a custom port", "https://aeivinternational.com:8443/x"],
    ["file:", "file:///etc/passwd"],
    ["javascript:", "javascript:alert(1)"],
    ["embedded credentials", "https://user:pw@aeivinternational.com/x"],
    ["a relative path", "/billing/blisswork"],
    ["not a string", 42],
    ["an empty string", ""],
    ["an absurdly long URL", "https://aeivinternational.com/" + "a".repeat(3000)],
  ])("refuses %s", (_name, raw) => {
    expect(billingHandoverUrl(raw)).toBeNull();
  });

  it("honours a configured staging origin and refuses a non-https or malformed one", () => {
    expect(billingHandoverUrl("https://staging.aeiv.test/billing/blisswork?session=x", "https://staging.aeiv.test")).not.toBeNull();
    expect(billingHandoverUrl(OK, "https://staging.aeiv.test")).toBeNull();
    expect(billingHandoverUrl("http://localhost:9/x", "http://localhost:9")).toBeNull();
    expect(billingHandoverUrl(OK, "not a url")).toBeNull();
  });
});
