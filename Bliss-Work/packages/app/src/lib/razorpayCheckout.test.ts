import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { loadRazorpayCheckout, RAZORPAY_CHECKOUT_SRC, RazorpayLoadError } from "./razorpayCheckout";

const tags = () => document.querySelectorAll(`script[src="${RAZORPAY_CHECKOUT_SRC}"]`);
const win = window as unknown as { Razorpay?: unknown };

beforeEach(() => {
  delete win.Razorpay;
  tags().forEach((t) => t.remove());
});
afterEach(() => {
  delete win.Razorpay;
  tags().forEach((t) => t.remove());
  vi.useRealTimers();
});

describe("loadRazorpayCheckout", () => {
  it("pins the official Razorpay checkout URL", () => {
    expect(RAZORPAY_CHECKOUT_SRC).toBe("https://checkout.razorpay.com/v1/checkout.js");
  });

  it("injects nothing at import time and nothing when Razorpay is already present", async () => {
    expect(tags()).toHaveLength(0);
    const ctor = vi.fn();
    win.Razorpay = ctor;
    await expect(loadRazorpayCheckout()).resolves.toBe(ctor);
    expect(tags()).toHaveLength(0);
  });

  it("injects exactly one async script, shared by concurrent callers, and resolves with window.Razorpay", async () => {
    const a = loadRazorpayCheckout();
    const b = loadRazorpayCheckout();
    expect(tags()).toHaveLength(1);
    expect((tags()[0] as HTMLScriptElement).async).toBe(true);
    const ctor = vi.fn();
    win.Razorpay = ctor;
    tags()[0]!.dispatchEvent(new Event("load"));
    await expect(a).resolves.toBe(ctor);
    await expect(b).resolves.toBe(ctor);
  });

  it("rejects, and removes its tag so a retry works, when the script fails to load", async () => {
    const first = loadRazorpayCheckout();
    tags()[0]!.dispatchEvent(new Event("error"));
    await expect(first).rejects.toBeInstanceOf(RazorpayLoadError);
    expect(tags()).toHaveLength(0);

    const second = loadRazorpayCheckout();
    expect(tags()).toHaveLength(1);
    const ctor = vi.fn();
    win.Razorpay = ctor;
    tags()[0]!.dispatchEvent(new Event("load"));
    await expect(second).resolves.toBe(ctor);
  });

  it("rejects when the script loads but does not expose Razorpay", async () => {
    const p = loadRazorpayCheckout();
    tags()[0]!.dispatchEvent(new Event("load"));
    await expect(p).rejects.toThrow(/without exposing Razorpay/);
    expect(tags()).toHaveLength(0);
  });

  it("gives up after the timeout", async () => {
    vi.useFakeTimers();
    const p = loadRazorpayCheckout();
    const settled = expect(p).rejects.toThrow(/timed out/);
    await vi.advanceTimersByTimeAsync(20_001);
    await settled;
    expect(tags()).toHaveLength(0);
  });
});
