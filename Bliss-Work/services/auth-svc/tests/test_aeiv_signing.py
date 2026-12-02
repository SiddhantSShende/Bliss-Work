"""Appendix B conformance vectors — must reproduce exactly."""
import json
import pytest
from app.billing import signing as s

EV_SECRET = "aeiv-test-secret-0123456789abcdef0123456789"
BW_SECRET = "blisswork-test-secret-0123456789abcdef01234"
T = 1800000000
BODY = '{"id":"evt_01J8Z3TESTVEC7R0000000000A","type":"subscription.activated","api_version":"1","created_at":"2027-01-15T08:00:00.000Z","data":{"organization_ref":"org_123","aeiv_customer_id":"cus_01J8Z3TESTVEC7R0000000000C","aeiv_subscription_id":"sub_01J8Z3TESTVEC7R0000000000S","status":"active","grants_access":true,"plan_type":"monthly","sku":"BLISS_SEAT_MONTHLY","quantity":10,"currency":"USD","amount_minor":3540,"period_start":"2027-01-15T08:00:00.000Z","period_end":"2027-02-14T08:00:00.000Z","next_billing_date":"2027-02-14T08:00:00.000Z","cancel_at_period_end":false,"version":1,"payment":{"reference":"pay_TESTVECTOR0001","amount_minor":3540,"tax_minor":540,"currency":"USD","invoice_number":"AEIV/2026-27/00001","paid_at":"2027-01-15T08:00:00.000Z"}}}'
EV_SIG = "t=1800000000,v1=d1fde3a2b5cf29a3cc49187e630989beb858651c151f6b7781e80e36f4f8767a"


def test_b1_event_signature():
    assert s.sign_event(EV_SECRET, T, BODY) == EV_SIG
    assert s.verify_event_signature(EV_SIG, BODY.encode(), EV_SECRET, T)


def test_b1_rejections():
    assert not s.verify_event_signature(EV_SIG, (BODY + " ").encode(), EV_SECRET, T)  # tampered
    assert not s.verify_event_signature(EV_SIG, BODY.encode(), "x" * 40, T)  # wrong key
    assert not s.verify_event_signature(EV_SIG, BODY.encode(), EV_SECRET, T + 301)  # stale
    assert not s.verify_event_signature(EV_SIG, BODY.encode(), EV_SECRET, T - 301)
    assert not s.verify_event_signature(None, BODY.encode(), EV_SECRET, T)
    assert not s.verify_event_signature("garbage", BODY.encode(), EV_SECRET, T)
    # rotation: repeated v1, any may match
    assert s.verify_event_signature("t=%d,v1=00,v1=%s" % (T, EV_SIG.split("v1=")[1]), BODY.encode(), EV_SECRET, T)


def test_b2_pull_signatures():
    p = "/billing/api/integrations/blisswork/subscriptions/org_123"
    assert s.sign_pull_request(BW_SECRET, T, "GET", p) == \
        "t=1800000000,v1=c4498b214b54c0a485b88e4f5d8dcd7cf6d52c77a989c3e0f7f5c43324edb44c"
    q = "/billing/api/integrations/blisswork/events?after=evt_01J8Z3TESTVEC7R0000000000A&limit=50"
    assert s.sign_pull_request(BW_SECRET, T, "GET", q) == \
        "t=1800000000,v1=eb0bde58ccb81060cad6c4d7dfc58be39374d7e00d49eab130eca0945f36e6c4"


def test_b3_handover_token():
    claims = {"purpose": "checkout", "org_id": "org_123", "org_name": "Acme Ltd", "admin_user_id": "user_9",
              "admin_email": "admin@acme.test", "jti": "jti-testvector-1", "iat": 1800000000, "exp": 1800000600,
              "return_url": "https://app.blisswork.example/settings/billing"}
    tok = s.mint_handover_token(claims, "bw1", BW_SECRET)
    assert tok.endswith(".lyVh31Cw_jV68Nraqx_UiZrZ9gSqqD-R_uQ61DjjLIM")
    assert tok.startswith("v1.eyJ2IjoxLCJraWQiOiJidzEiLCJwdXJwb3NlIjoiY2hlY2tvdXQi")


def test_parse_secrets():
    assert s.parse_secrets("a:%s,b:%s" % ("x" * 32, "y" * 32))[0][0] == "a"
    with pytest.raises(ValueError):
        s.parse_secrets("a:short")


@pytest.mark.parametrize("header", [
    "t=²,v1=abc",                 # str.isdigit() is True, int() raises
    "t=" + "9" * 5000 + ",v1=abc",    # beyond int()'s digit-conversion limit
    "t=1700000000,v1=éé",    # compare_digest() raises TypeError on non-ASCII str
    "t=1700000000,v1=" + "a" * 5000,
    "t=٣٤,v1=abc",           # Arabic-indic digits
    ",,,=,t=,v1=",
])
def test_a_malformed_signature_header_fails_verification_instead_of_raising(header):
    from app.billing import signing

    assert signing.verify_event_signature(header, b"{}", "s" * 32, 1700000000) is False
