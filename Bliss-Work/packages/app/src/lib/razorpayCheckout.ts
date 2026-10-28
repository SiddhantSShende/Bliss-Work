/**
 * Thin wrapper around Razorpay's Checkout.js (https://checkout.razorpay.com/v1/checkout.js).
 *
 * Loads the script on demand (never bundled eagerly) and opens Checkout for
 * a purchase's CURRENT order. The success callback is NOT trusted on its
 * own — Billing.tsx always sends it to the backend's /confirm endpoint,
 * which independently re-verifies the payment with Razorpay before
 * settling. This module never touches credits/balance state itself.
 */

declare global {
  interface Window {
    Razorpay?: new (options: RazorpayCheckoutOptions) => { open: () => void };
  }
}

export interface RazorpayCheckoutOptions {
  key: string;
  order_id: string;
  amount?: number;
  currency?: string;
  name?: string;
  handler: (response: { razorpay_order_id: string; razorpay_payment_id: string; razorpay_signature: string }) => void;
  modal?: { ondismiss?: () => void };
}

const SCRIPT_URL = "https://checkout.razorpay.com/v1/checkout.js";
let scriptPromise: Promise<void> | null = null;

function loadScript(): Promise<void> {
  if (window.Razorpay) return Promise.resolve();
  if (scriptPromise) return scriptPromise;

  scriptPromise = new Promise<void>((resolve, reject) => {
    const existing = document.querySelector<HTMLScriptElement>(`script[src="${SCRIPT_URL}"]`);
    if (existing) {
      existing.addEventListener("load", () => resolve());
      existing.addEventListener("error", () => reject(new Error("razorpay checkout script failed to load")));
      return;
    }
    const script = document.createElement("script");
    script.src = SCRIPT_URL;
    script.async = true;
    script.onload = () => resolve();
    script.onerror = () => reject(new Error("razorpay checkout script failed to load"));
    document.body.appendChild(script);
  }).catch((err) => {
    // Let a subsequent call retry loading instead of permanently failing.
    scriptPromise = null;
    throw err;
  });
  return scriptPromise;
}

export async function openRazorpayCheckout(options: RazorpayCheckoutOptions): Promise<void> {
  await loadScript();
  if (!window.Razorpay) {
    throw new Error("razorpay checkout script loaded but window.Razorpay is unavailable");
  }
  new window.Razorpay(options).open();
}
