"""Executable matrix over billing-svc's REAL Settings class (fake keys only; no network, no host env). Run inside the sandbox image:
   docker run --rm --network none ... python /tools/config_failclosed_matrix.py
Prints, per environment, whether donation checkout / INR credit purchases / the direct webhook could be enabled."""
import os, sys
FAKE_LIVE, FAKE_TEST, FAKE_SECRET, FAKE_WH = "rzp_live_FAKEKEYFAKEKEY", "rzp_test_FAKEKEYFAKEKEY", "fake-secret-not-real", "fake-webhook-not-real"
NAMES = ["RAZORPAY_ENABLED", "RAZORPAY_KEY_ID", "RAZORPAY_KEY_SECRET", "RAZORPAY_WEBHOOK_SECRET", "DONATIONS_ENABLED",
         "DONATIONS_ALLOW_LIVE", "RAZORPAY_DIRECT_WEBHOOK_ENABLED", "DONATIONS_AEIV_HOSTED_SYNC_ENABLED", "razorpay_enabled"]
sys.path.insert(0, "/repo/services/billing-svc")
from app.config import Settings  # noqa: E402


def run(env: dict):
    for n in NAMES:
        os.environ.pop(n, None)
    os.environ.update(env)
    try:
        s = Settings()
    except Exception as exc:  # noqa: BLE001
        return {"parse": "ERROR:" + type(exc).__name__}
    en, reason, mode = s.donations_checkout_state
    return {"parse": "ok", "donations": ("ENABLED" if en else f"off({reason})"), "purchases_INR": "ON" if s.razorpay_ready else "off",
            "api_ready": s.razorpay_api_ready, "direct_wh": s.razorpay_direct_webhook_enabled, "readyz_errors": s.razorpay_config_errors}


BASE_LIVE = {"RAZORPAY_KEY_ID": FAKE_LIVE, "RAZORPAY_KEY_SECRET": FAKE_SECRET, "RAZORPAY_WEBHOOK_SECRET": FAKE_WH}   # today's .env.prod shape (live key, webhook secret present)
cases = [("A0 key+secret+webhook present, RAZORPAY_ENABLED UNSET (the post-recreate state)", dict(BASE_LIVE))]
for v in ["false", "False", "FALSE", "0", "no", "off", "n", "f", "", " false ", "disabled", "garbage"]:
    cases.append((f"A  RAZORPAY_ENABLED={v!r}", {**BASE_LIVE, "RAZORPAY_ENABLED": v}))
for v in ["true", "TRUE", "1", "yes", "on", "y", "t"]:
    cases.append((f"B  RAZORPAY_ENABLED={v!r} (live key, no ALLOW_LIVE)", {**BASE_LIVE, "RAZORPAY_ENABLED": v}))
cases += [
    ("C1 enabled, live key, ALLOW_LIVE=true", {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true"}),
    ("C2 enabled, TEST key, no ALLOW_LIVE", {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "RAZORPAY_KEY_ID": FAKE_TEST}),
    ("C3 enabled, live key, ALLOW_LIVE=true, DONATIONS_ENABLED=false", {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true", "DONATIONS_ENABLED": "false"}),
    ("C4 enabled, live key, ALLOW_LIVE=true, NO webhook secret", {k: v for k, v in {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true"}.items() if k != "RAZORPAY_WEBHOOK_SECRET"}),
    ("C5 enabled but key id empty", {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "RAZORPAY_KEY_ID": ""}),
    ("C6 enabled, key id with an unknown prefix", {**BASE_LIVE, "RAZORPAY_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true", "RAZORPAY_KEY_ID": "weird_key_id"}),
    ("D1 DONATIONS_ENABLED=true / ALLOW_LIVE=true but RAZORPAY_ENABLED=false", {**BASE_LIVE, "RAZORPAY_ENABLED": "false", "DONATIONS_ENABLED": "true", "DONATIONS_ALLOW_LIVE": "true"}),
    ("D2 lower-case variable name razorpay_enabled=true (name is case-insensitive)", {**BASE_LIVE, "razorpay_enabled": "true", "DONATIONS_ALLOW_LIVE": "true"}),
    ("E1 direct webhook flag on, disabled gateway", {**BASE_LIVE, "RAZORPAY_ENABLED": "false", "RAZORPAY_DIRECT_WEBHOOK_ENABLED": "true"}),
    ("E2 nothing set at all", {}),
]
w = max(len(c[0]) for c in cases)
print(f"{'case':<{w}}  parse | donations | purchases_INR | api_ready | direct_wh | readyz_errors")
for name, env in cases:
    r = run(env)
    if r["parse"] != "ok":
        print(f"{name:<{w}}  {r['parse']}  (service would not start)")
    else:
        print(f"{name:<{w}}  ok | {r['donations']} | {r['purchases_INR']} | {r['api_ready']} | {r['direct_wh']} | {r['readyz_errors']}")
