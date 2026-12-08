"""Before/after matrix of the payment feature switches over billing-svc's REAL Settings class (fake keys; no network; no host env).
Run inside the sandbox image against ANY checkout:  python /tools/flag_matrix.py   (REPO mounted at /repo)
On the original candidate the new variables are unknown to Settings, which is exactly what shows the old coupling."""
import os, sys
sys.path.insert(0, "/repo/services/billing-svc")
from app.config import Settings  # noqa: E402

NAMES = ["RAZORPAY_ENABLED", "RAZORPAY_DONATIONS_ENABLED", "RAZORPAY_PURCHASES_ENABLED", "DONATIONS_ENABLED", "DONATIONS_ALLOW_LIVE",
         "RAZORPAY_DIRECT_WEBHOOK_ENABLED", "RAZORPAY_KEY_ID", "RAZORPAY_KEY_SECRET", "RAZORPAY_WEBHOOK_SECRET"]
LIVE, TEST, SEC, WH = "rzp_live_FAKEKEYFAKEKEY", "rzp_test_FAKEKEYFAKEKEY", "fake-secret", "fake-webhook"
BASE = {"RAZORPAY_KEY_ID": LIVE, "RAZORPAY_KEY_SECRET": SEC, "RAZORPAY_WEBHOOK_SECRET": WH}   # today's .env.prod shape


def run(env):
    for n in NAMES:
        os.environ.pop(n, None)
    os.environ.update(env)
    try:
        s = Settings()
    except Exception as exc:  # noqa: BLE001
        return "SERVICE WON'T START (" + type(exc).__name__ + ")"
    en, reason, mode = s.donations_checkout_state
    return f"donations={'ON' if en else 'off(' + str(reason) + ')'}  purchases_INR={'ON' if s.razorpay_ready else 'off'}"


cases = [
    ("1  nothing set", {}),
    ("2  master only (live key + webhook secret present)", {**BASE, "RAZORPAY_ENABLED": "true"}),
    ("3  master=false", {**BASE, "RAZORPAY_ENABLED": "false"}),
    ("4  master + DONATIONS flag (test key)", {**BASE, "RAZORPAY_KEY_ID": TEST, "RAZORPAY_ENABLED": "true", "RAZORPAY_DONATIONS_ENABLED": "true"}),
    ("5  master + DONATIONS flag + live key, no ALLOW_LIVE", {**BASE, "RAZORPAY_ENABLED": "true", "RAZORPAY_DONATIONS_ENABLED": "true"}),
    ("6  master + DONATIONS flag + live key + ALLOW_LIVE", {**BASE, "RAZORPAY_ENABLED": "true", "RAZORPAY_DONATIONS_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true"}),
    ("7  master + PURCHASES flag", {**BASE, "RAZORPAY_ENABLED": "true", "RAZORPAY_PURCHASES_ENABLED": "true"}),
    ("8  master + both flags", {**BASE, "RAZORPAY_KEY_ID": TEST, "RAZORPAY_ENABLED": "true", "RAZORPAY_DONATIONS_ENABLED": "true", "RAZORPAY_PURCHASES_ENABLED": "true"}),
    ("9  feature flags WITHOUT master", {**BASE, "RAZORPAY_DONATIONS_ENABLED": "true", "RAZORPAY_PURCHASES_ENABLED": "true"}),
    ("10 RAZORPAY_ENABLED=''  (blank)", {**BASE, "RAZORPAY_ENABLED": ""}),
    ("11 RAZORPAY_ENABLED=' false ' (spaces)", {**BASE, "RAZORPAY_ENABLED": " false "}),
    ("12 RAZORPAY_ENABLED='garbage'", {**BASE, "RAZORPAY_ENABLED": "garbage"}),
    ("13 RAZORPAY_DONATIONS_ENABLED='' with master on", {**BASE, "RAZORPAY_ENABLED": "true", "RAZORPAY_DONATIONS_ENABLED": ""}),
    ("14 direct webhook flag on, master on, no feature flag", {**BASE, "RAZORPAY_ENABLED": "true", "RAZORPAY_DIRECT_WEBHOOK_ENABLED": "true"}),
]
w = max(len(c[0]) for c in cases)
for name, env in cases:
    print(f"{name:<{w}}  {run(env)}")
