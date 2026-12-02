/**
 * Lazy, de-duplicated loader for Razorpay Standard Checkout (checkout.js), plus the slice of its API the donation
 * flow uses. The script is only injected the first time a donor actually starts a payment, and never twice.
 *
 * Checkout's callbacks are NOT proof of payment: callers must send the result to the backend and trust only its
 * answer (see SettingsSupport.tsx).
 */
export const RAZORPAY_CHECKOUT_SRC = "https://checkout.razorpay.com/v1/checkout.js";
const LOAD_TIMEOUT_MS = 20_000;

export type RazorpaySuccessResponse = {
  razorpay_payment_id: string;
  razorpay_order_id: string;
  razorpay_signature: string;
};

export type RazorpayFailureResponse = {
  error?: { code?: string; description?: string; reason?: string; metadata?: { order_id?: string; payment_id?: string } };
};

export type RazorpayOptions = {
  key: string;
  order_id: string;
  amount: number;
  currency: string;
  name: string;
  description?: string;
  prefill?: { name?: string; email?: string };
  theme?: { color?: string };
  handler: (response: RazorpaySuccessResponse) => void;
  modal?: { ondismiss?: () => void; confirm_close?: boolean };
};

export interface RazorpayInstance {
  open(): void;
  close?(): void;
  on(event: "payment.failed", callback: (response: RazorpayFailureResponse) => void): void;
}

export type RazorpayConstructor = new (options: RazorpayOptions) => RazorpayInstance;

export class RazorpayLoadError extends Error {
  constructor(message = "Razorpay Checkout failed to load") {
    super(message);
    this.name = "RazorpayLoadError";
  }
}

let inFlight: Promise<RazorpayConstructor> | null = null;

function existing(): RazorpayConstructor | null {
  const ctor = (window as unknown as { Razorpay?: unknown }).Razorpay;
  return typeof ctor === "function" ? (ctor as RazorpayConstructor) : null;
}

/** Resolves with `window.Razorpay`, injecting ONE script tag if needed. A failed load removes its tag and clears
 *  the cached promise, so the donor can simply try again. */
export function loadRazorpayCheckout(): Promise<RazorpayConstructor> {
  const ready = existing();
  if (ready) return Promise.resolve(ready);
  if (inFlight) return inFlight;

  inFlight = new Promise<RazorpayConstructor>((resolve, reject) => {
    let script = document.querySelector<HTMLScriptElement>(`script[src="${RAZORPAY_CHECKOUT_SRC}"]`);
    if (!script) {
      script = document.createElement("script");
      script.src = RAZORPAY_CHECKOUT_SRC;
      script.async = true;
      document.head.appendChild(script);
    }
    const tag = script;
    const cleanup = () => {
      window.clearTimeout(timer);
      tag.removeEventListener("load", onLoad);
      tag.removeEventListener("error", onError);
    };
    const fail = (error: RazorpayLoadError) => {
      cleanup();
      tag.remove(); // a stale, failed tag would make the next attempt wait for an event that never fires
      inFlight = null;
      reject(error);
    };
    const onLoad = () => {
      const ctor = existing();
      if (!ctor) return fail(new RazorpayLoadError("Razorpay Checkout loaded without exposing Razorpay"));
      cleanup();
      inFlight = null;
      resolve(ctor);
    };
    const onError = () => fail(new RazorpayLoadError());
    const timer = window.setTimeout(() => fail(new RazorpayLoadError("Razorpay Checkout timed out")), LOAD_TIMEOUT_MS);
    tag.addEventListener("load", onLoad);
    tag.addEventListener("error", onError);
  });
  return inFlight;
}
