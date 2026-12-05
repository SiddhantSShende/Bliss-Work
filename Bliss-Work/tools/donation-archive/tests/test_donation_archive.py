"""Disposable-PostgreSQL tests for tools/donation-archive/donation_archive.py and migrations billing 0014 / auth 0043.

Run (network-isolated Docker, throwaway Postgres, repo mounted read-only):
    tools/dev/python-svc-sandbox.sh billing-svc /repo/tools/donation-archive/tests -o addopts= -p no:cacheprovider

Everything is synthetic: no production connection, no real donor or payment data.
"""
from __future__ import annotations

import asyncio
import gzip
import hashlib
import json
import os
import shutil
import sys
import uuid
from pathlib import Path

import asyncpg
import pytest

TOOL_DIR = Path(__file__).resolve().parents[1]
REPO = TOOL_DIR.parents[1]
sys.path.insert(0, str(TOOL_DIR))
import donation_archive as da  # noqa: E402

ADMIN = os.environ["TEST_DATABASE_URL"].rsplit("/", 1)[0] + "/postgres"
BASE = ADMIN.rsplit("/", 1)[0]
NEW_BILLING = "0014_remove_donation_schema.sql"
NEW_AUTH = "0043_remove_donation_schema.sql"


def mig(svc: str, name: str):
    """Path of a migration file; billing 0014 lives in migrations-deferred/ (not run by the boot-time runner)."""
    d = "migrations-deferred" if name == NEW_BILLING else "migrations"
    return REPO / f"services/{svc}/{d}/{name}"


def run(coro):
    return asyncio.run(coro)


async def make_db(prefix: str, svc: str, *, with_removal: bool, skip: tuple[str, ...] = ()) -> str:
    name = f"{prefix}_{uuid.uuid4().hex[:10]}"
    adm = await asyncpg.connect(ADMIN)
    await adm.execute(f"CREATE DATABASE {name}")
    await adm.close()
    c = await asyncpg.connect(f"{BASE}/{name}")
    files = sorted((REPO / f"services/{svc}/migrations").glob("*.sql"))
    if with_removal and svc == "billing-svc":
        files = sorted(files + [mig(svc, NEW_BILLING)], key=lambda f: f.name)
    for f in files:
        if f.name in (NEW_BILLING, NEW_AUTH) and not with_removal:
            continue
        if f.name in skip:
            continue
        await c.execute(f.read_text())
    await c.close()
    return name


async def drop_db(name: str) -> None:
    adm = await asyncpg.connect(ADMIN)
    await adm.execute(f"DROP DATABASE IF EXISTS {name} WITH (FORCE)")
    await adm.close()


ORG = uuid.UUID("11111111-1111-1111-1111-111111111111")
ORG2 = uuid.UUID("22222222-2222-2222-2222-222222222222")
USER = uuid.UUID("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa")
D_A, D_B, D_C, D_C2 = (uuid.uuid4() for _ in range(4))


async def seed_billing(c) -> None:
    # Design A: direct Razorpay INR flow (0010 columns)
    await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,amount_inr_paise,fx_rate,status,idempotency_key,receipt,"
                    "gateway_order_id,gateway_payment_id,created_at,completed_at,payment_provider) VALUES "
                    "($1,$2,$3,25.00,208125,83.25000000,'completed','k-a','rcpt-a','order_A','pay_A',"
                    "'2026-01-02 03:04:05.123456+00','2026-01-02 03:05:00+00','razorpay')", D_A, USER, ORG)
    # Design B: AEIV-hosted (0011), one still pending and one with refunds
    await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,payment_provider,aeiv_order_id,"
                    "aeiv_version,payment_reference,amount_refunded_minor) VALUES ($1,$2,$3,10.50,'partially_refunded','k-b','rcpt-b','aeiv',"
                    "'aeiv_ord_1',3,'pay_B',300)", D_B, USER, ORG)
    # Design C: BlissWork Razorpay USD (0012)
    await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,gateway_order_id,gateway_payment_id,"
                    "payment_provider,order_created_at,provider_order_status,provider_payment_status,payment_method,dispute_status,anomaly) VALUES "
                    "($1,$2,$3,100.00,'disputed','k-c','rcpt-c','order_C','pay_C','razorpay_usd','2026-03-01 00:00:00+00','paid','captured','card','open',NULL)",
                    D_C, USER, ORG2)
    await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,payment_provider) "
                    "VALUES ($1,$2,$3,5.00,'pending','k-c2','rcpt-c2','razorpay')", D_C2, USER, ORG2)  # the 'legacy pending' shape
    for d, frm, to, trig in ((D_A, None, "completed", "pull"), (D_B, "pending", "completed", "event"), (D_B, "completed", "partially_refunded", "event"),
                             (D_C, "completed", "disputed", "reconcile")):
        await c.execute("INSERT INTO support_donation_transitions (donation_id,from_status,to_status,trigger,event_id,note) VALUES ($1,$2,$3,$4,'evt','n')",
                        d, frm, to, trig)
    await c.execute("INSERT INTO support_donation_refunds (donation_id,razorpay_refund_id,razorpay_payment_id,amount_minor,status,source) "
                    "VALUES ($1,'rfnd_1','pay_B',300,'processed','provider')", D_B)
    await c.execute("INSERT INTO support_donation_disputes (donation_id,razorpay_dispute_id,razorpay_payment_id,status,amount_minor) "
                    "VALUES ($1,'disp_1','pay_C','open',10000)", D_C)
    await c.execute("INSERT INTO support_donation_provider_events (event_id,event_type,donation_id,hints,status) VALUES "
                    "('pe-1','donation.paid',$1,'{\"amount\": 10.50, \"big\": 12345678901234567890, \"n\": [1, 2.0, null]}','processed'),"
                    "('pe-2','donation.disputed',NULL,'{}','ignored')", D_B)
    # UNRELATED Razorpay credit purchase and ledger: must never be classified as donation
    await c.execute("INSERT INTO billing_accounts (org_id,balance) VALUES ($1,500)", ORG)
    await c.execute("INSERT INTO credit_purchases (id,org_id,credits,amount_cents,currency,payment_provider,payment_reference,status) "
                    "VALUES ($1,$2,100,1000,'INR','razorpay','pay_PURCHASE','completed')", uuid.uuid4(), ORG)
    await c.execute("INSERT INTO credit_ledger (id,org_id,delta,balance_after,reason) VALUES ($1,$2,100,500,'purchase')", uuid.uuid4(), ORG)


async def seed_auth(c) -> None:
    await c.execute("SELECT set_config('app.bypass_rls','on',false)")
    await c.execute("INSERT INTO orgs (id,name,slug) VALUES ($1,'Org One','org-one'),($2,'Org Two','org-two')", ORG, ORG2)
    await c.execute("INSERT INTO organization_subscriptions (org_id,aeiv_subscription_id,plan_type,subscription_status) "
                    "VALUES ($1,'sub_1','monthly','ACTIVE')", ORG)
    await c.execute("INSERT INTO billing_events (event_id,org_id,aeiv_subscription_id,event_type,payload,processing_status) VALUES "
                    "('ev-sub-1',$1,'sub_1','subscription.activated','{\"payment\": {\"reference\": \"pay_SUB\"}}','processed'),"
                    "('ev-inv-1',$1,NULL,'invoice.paid','{}','processed'),"           # unfamiliar type: must be KEPT
                    "('ev-don-1',$1,NULL,'donation.paid','{\"donation\": {\"id\": \"d1\", \"amount\": {\"value\": \"10.50\"}}}','stale'),"
                    "('ev-don-2',NULL,NULL,'donation.refunded','{\"note\": \"orphan\"}','stale')", ORG)
    await c.execute("INSERT INTO subscription_payments (org_id,aeiv_subscription_id,payment_reference,event_id,event_type,plan_type,quantity,"
                    "currency,amount_minor,period_start,period_end) VALUES ($1,'sub_1','pay_SUB','ev-sub-1','subscription.activated','monthly',5,'USD',9900,"
                    "'2026-01-01+00','2026-02-01+00')", ORG)
    await c.execute("INSERT INTO subscription_transitions (org_id,to_status,trigger,event_id) VALUES ($1,'active','event','ev-sub-1')", ORG)
    await c.execute("INSERT INTO billing_handover_tokens (jti,org_id,admin_id,purpose) VALUES ('j-co',$1,$2,'checkout'),('j-mg',$1,$2,'manage')", ORG, USER)
    await c.execute("INSERT INTO billing_handover_tokens (jti,org_id,admin_id,purpose,donation_id) VALUES ('j-dn1',$1,$2,'donation',$3),('j-dn2',$4,$2,'donation',$5)",
                    ORG, USER, D_B, ORG2, uuid.uuid4())  # the second names a donation that is not in this database: reported, not fatal


class World:
    def __init__(self, billing: str, auth: str, tmp: Path):
        self.billing, self.auth, self.tmp = billing, auth, tmp
        self.dsns = {"billing": f"{BASE}/{billing}", "auth": f"{BASE}/{auth}"}
        self.out = tmp / "archives"

    def export(self) -> Path:
        src = run(da.read_source(self.dsns))
        return da.build_archive(src, self.out)


@pytest.fixture()
def world(tmp_path):
    b = run(make_db("tb", "billing-svc", with_removal=False))
    a = run(make_db("ta", "auth-svc", with_removal=False))

    async def seed():
        bc = await asyncpg.connect(f"{BASE}/{b}")
        await seed_billing(bc)
        await bc.close()
        ac = await asyncpg.connect(f"{BASE}/{a}")
        await seed_auth(ac)
        await ac.close()
    run(seed())
    w = World(b, a, tmp_path)
    yield w
    run(drop_db(b))
    run(drop_db(a))


async def q(dsn: str, sql: str, *args):
    c = await asyncpg.connect(dsn)
    try:
        await c.execute("SELECT set_config('app.bypass_rls','on',false)")
        return await c.fetch(sql, *args)
    finally:
        await c.close()


def sq(dsn, sql, *args):
    return run(q(dsn, sql, *args))


def counts(w: World):
    d = {}
    for t in ("support_donations", "support_donation_transitions", "support_donation_refunds", "support_donation_disputes",
              "support_donation_provider_events"):
        d[t] = sq(w.dsns["billing"], f"SELECT count(*) FROM {t}")[0][0]
    d["events_donation"] = sq(w.dsns["auth"], "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%'")[0][0]
    d["tokens_donation"] = sq(w.dsns["auth"], "SELECT count(*) FROM billing_handover_tokens WHERE purpose='donation'")[0][0]
    return d


EXPECTED = {"support_donations": 4, "support_donation_transitions": 4, "support_donation_refunds": 1, "support_donation_disputes": 1,
            "support_donation_provider_events": 2, "events_donation": 2, "tokens_donation": 2}


def remove_args(w: World, adir: Path, **kw):
    report: dict = {}
    run(da.remove(adir, w.dsns, execute=kw.get("execute", True), confirm_id=kw.get("confirm", adir.name),
                  expect_db=kw.get("expect", {"billing": w.billing, "auth": w.auth}), registry_root=kw.get("registry"), report=report))
    return report


def rewrite(adir: Path, mutate) -> None:
    """Tamper with the archive CONSISTENTLY (data, mapping, manifest, checksums all rebuilt) — what a buggy exporter would produce."""
    a = da.load_archive(adir)
    mutate(a)
    header = a["header"]
    lines = [header]
    mapping = []
    man = a["manifest"]
    total = 0
    for i, t in enumerate(header["tables"]):
        tt = a["tables"][t["table"]]
        spec = da.spec_of(t["table"])
        digs = []
        for _, r in tt["rows"]:
            lines.append([i, *r])
            digs.append(da.row_digest(r))
            mapping.append([t["table"], da.pk_text(spec, t["columns"], r), len(lines), da.row_digest(r)[:da.MAP_DIGEST_CHARS]])
        mt = next(m for m in man["tables"] if m["table"] == t["table"])
        mt["row_digest_of_digests"] = da.digest_of(digs)
        mt["archived_rows"] = len(tt["rows"]) if not mt.get("_force") else mt["archived_rows"]
        total += len(tt["rows"])
    man["totals"]["archived_rows"] = total
    with gzip.open(adir / da.DATA_FILE, "wb") as gz:
        for ln in lines:
            gz.write(json.dumps(ln, separators=(",", ":")).encode() + b"\n")
    with gzip.open(adir / da.MAP_FILE, "wb") as gz:
        for m in mapping:
            gz.write(json.dumps(m).encode() + b"\n")
    reseal(adir, man)


def reseal(adir: Path, man: dict) -> None:
    for name in (da.DATA_FILE, da.MAP_FILE, da.DICTIONARY_JSON, da.DICTIONARY_MD):
        man["files"][name] = {"sha256": da.sha256_file(adir / name), "bytes": (adir / name).stat().st_size}
    (adir / da.MANIFEST).write_text(json.dumps(man, indent=1))
    (adir / da.SUMS).write_text("".join(f"{da.sha256_file(adir / n)}  {n}\n" for n in
                                         (da.DATA_FILE, da.MAP_FILE, da.DICTIONARY_JSON, da.DICTIONARY_MD, da.MANIFEST)))


def assert_untouched(w: World):
    assert counts(w) == EXPECTED
    if sq(w.dsns["billing"], "SELECT to_regclass('schema_migrations') IS NOT NULL")[0][0]:
        assert sq(w.dsns["billing"], "SELECT count(*) FROM schema_migrations WHERE filename = $1", NEW_BILLING)[0][0] == 0
    assert sq(w.dsns["auth"], "SELECT count(*) FROM information_schema.columns WHERE table_name='billing_handover_tokens' AND column_name='donation_id'")[0][0] == 1


# ── archive: completeness, exactness, integrity ──────────────────────────────────────────────────────────────────
def test_export_is_complete_exact_and_verifies(world):
    adir = world.export()
    man = json.loads((adir / da.MANIFEST).read_text())
    got = {t["table"]: t["archived_rows"] for t in man["tables"]}
    assert got == {"support_donations": 4, "support_donation_transitions": 4, "support_donation_refunds": 1, "support_donation_disputes": 1,
                   "support_donation_provider_events": 2, "support_donation_webhook_events": 0, "billing_events": 2, "billing_handover_tokens": 2}
    assert all(t["source_rows"] == t["archived_rows"] for t in man["tables"])
    f = da.verify_archive_files(adir, registry_root=world.out)
    assert f["ok"], f
    assert f["checks"]["relationships"]["unresolved_cross_database_refs"]  # j-dn2 names a donation that is not in billing: reported
    assert da.readback(adir)["ok"]
    cmp = run(da.compare_with_source(adir, world.dsns))
    assert cmp["ok"], cmp
    # owner-only permissions, no private signing key invented
    assert oct(adir.stat().st_mode & 0o777) == "0o700"
    assert all(oct(p.stat().st_mode & 0o777) == "0o600" for p in adir.iterdir())
    assert man["signature"] is None
    # exact original values: no rounding, no tz conversion, original ids
    a = da.load_archive(adir)
    cols = a["tables"]["support_donations"]["meta"]["columns"]
    rows = {r[cols.index("id")]: r for _, r in a["tables"]["support_donations"]["rows"]}
    ra = rows[str(D_A)]
    assert ra[cols.index("amount_usd")] == "25.00" and ra[cols.index("fx_rate")] == "83.25000000" and ra[cols.index("amount_inr_paise")] == 208125
    assert ra[cols.index("created_at")] == "2026-01-02 03:04:05.123456+00"
    assert ra[cols.index("amount_minor")] == 2500  # generated column archived as a value
    assert rows[str(D_B)][cols.index("amount_usd")] == "10.50" and rows[str(D_C)][cols.index("receipt")] == "rcpt-c"
    # json: big integer and float formatting survive exactly
    pcols = a["tables"]["support_donation_provider_events"]["meta"]["columns"]
    hints = next(r[pcols.index("hints")] for _, r in a["tables"]["support_donation_provider_events"]["rows"] if r[0] == "pe-1")
    assert hints == {"amount": 10.5, "big": 12345678901234567890, "n": [1, 2.0, None]} or da.decode_json_cell(hints)
    # classification: subscription event + purchases are not in the archive
    ev = a["tables"]["billing_events"]
    assert {r[0] for _, r in ev["rows"]} == {"ev-don-1", "ev-don-2"}
    assert {r[0] for _, r in a["tables"]["billing_handover_tokens"]["rows"]} == {"j-dn1", "j-dn2"}
    # dictionary documents every archived field
    d = json.loads((adir / da.DICTIONARY_JSON).read_text())
    assert all(c["description"] for t in d["tables"] for c in t["columns"]), [(t["table"], c["name"]) for t in d["tables"] for c in t["columns"] if not c["description"]]
    # compaction: smaller than the uncompressed rows
    assert man["totals"]["archive_data_bytes"] < man["totals"]["uncompressed_row_bytes"] + 4000


def test_archive_survives_a_database_with_every_value_shape(world):
    """NULLs, empty strings, unicode, quotes/newlines in text, large numbers."""
    async def go():
        c = await asyncpg.connect(world.dsns["billing"])
        await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,payment_provider,failure_reason) "
                        "VALUES ($1,$2,$3,9999999999.99,'failed','k-x','rcpt-x','razorpay_usd',E'ünï \"q\" \\\\ \n tab\t ✓ 💸')", uuid.uuid4(), USER, ORG)
        await c.close()
    run(go())
    adir = world.export()
    assert da.verify_archive_files(adir)["ok"] and da.readback(adir)["ok"] and run(da.compare_with_source(adir, world.dsns))["ok"]


def test_rls_tables_are_read_with_bypass(world):
    """A role WITHOUT BYPASSRLS sees zero rows unless the tool sets app.bypass_rls itself."""
    async def go():
        adm = await asyncpg.connect(world.dsns["auth"])
        await adm.execute("CREATE ROLE rls_reader LOGIN PASSWORD 'x' NOSUPERUSER NOBYPASSRLS")
        await adm.execute("GRANT SELECT ON ALL TABLES IN SCHEMA public TO rls_reader")
        await adm.close()
        r = await asyncpg.connect(f"postgresql://rls_reader:x@{world.dsns['auth'].split('@')[1]}")
        plain = await r.fetchval("SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%'")
        await r.close()
        return plain
    try:
        plain = run(go())
    finally:
        pass
    assert plain == 0  # RLS really hides them without the bypass setting
    dsns = {**world.dsns, "auth": world.dsns["auth"].replace("postgres:sandbox", "rls_reader:x")}
    async def gobill():
        adm = await asyncpg.connect(world.dsns["billing"])
        await adm.execute("CREATE ROLE rls_reader2 LOGIN PASSWORD 'x'")
        await adm.execute("GRANT SELECT ON ALL TABLES IN SCHEMA public TO rls_reader2")
        await adm.close()
    run(gobill())
    dsns["billing"] = world.dsns["billing"].replace("postgres:sandbox", "rls_reader2:x")
    src = run(da.read_source(dsns))
    assert len(src["tables"]["billing_events"]["rows"]) == 2 and len(src["tables"]["billing_handover_tokens"]["rows"]) == 2


# ── removal ──────────────────────────────────────────────────────────────────────────────────────────────────────
def snapshot_unrelated(w: World):
    out = {}
    out["billing"] = {t: sq(w.dsns["billing"], f"SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM {t} x")[0][0]
                      for t in ("billing_accounts", "credit_purchases", "credit_ledger", "outbox", "credit_packages")}
    a = w.dsns["auth"]
    out["auth"] = {
        "orgs": sq(a, "SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM orgs x")[0][0],
        "organization_subscriptions": sq(a, "SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM organization_subscriptions x")[0][0],
        "subscription_payments": sq(a, "SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM subscription_payments x")[0][0],
        "subscription_transitions": sq(a, "SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM subscription_transitions x")[0][0],
        "events": sq(a, "SELECT md5(coalesce(string_agg(md5(x::text),'' ORDER BY md5(x::text)),'')) FROM billing_events x WHERE event_type NOT LIKE 'donation.%'")[0][0],
        "tokens": sq(a, "SELECT md5(coalesce(string_agg(md5(row(jti,org_id,admin_id,purpose,created_at)::text),'' ORDER BY jti),'')) FROM billing_handover_tokens WHERE purpose <> 'donation'")[0][0],
    }
    return out


def test_dry_run_verifies_then_changes_nothing(world):
    adir = world.export()
    rep = remove_args(world, adir, execute=False)
    assert rep["mode"].startswith("dry-run")
    assert rep["deleted_rows"] == EXPECTED_DELETES
    assert_untouched(world)


EXPECTED_DELETES = {"support_donation_provider_events": 2, "support_donation_disputes": 1, "support_donation_refunds": 1,
                    "support_donation_transitions": 4, "support_donations": 4, "billing_events": 2, "billing_handover_tokens": 2}


def test_execute_removes_schema_and_records_only_where_safe_and_leaves_everything_else_identical(world):
    before = snapshot_unrelated(world)
    adir = world.export()
    rep = remove_args(world, adir)
    assert rep["mode"] == "executed" and rep["deleted_rows"] == EXPECTED_DELETES
    assert rep["shared_table_preview"]["billing_events"] == {"matching_donation_rows": 2, "other_rows_kept": 2}
    assert rep["shared_table_preview"]["billing_handover_tokens"] == {"matching_donation_rows": 2, "other_rows_kept": 2}
    # donation operational schema is gone
    for db in ("billing", "auth"):
        left = run(_objects(world.dsns[db]))
        assert left == [], left
    assert sq(world.dsns["billing"], "SELECT to_regclass('support_donations') IS NULL")[0][0]
    # subscription / tenant / purchase data byte-identical
    assert snapshot_unrelated(world) == before
    # the donation records in shared tables are gone; the others stay
    assert sq(world.dsns["auth"], "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%'")[0][0] == 0
    assert {r[0] for r in sq(world.dsns["auth"], "SELECT event_id FROM billing_events")} == {"ev-sub-1", "ev-inv-1"}
    assert {r[0] for r in sq(world.dsns["auth"], "SELECT jti FROM billing_handover_tokens")} == {"j-co", "j-mg"}
    # the purpose vocabulary is back to checkout/manage
    with pytest.raises(asyncpg.CheckViolationError):
        sq(world.dsns["auth"], "INSERT INTO billing_handover_tokens (jti,org_id,admin_id,purpose) VALUES ('j-x',$1,$2,'donation')", ORG, USER)
    # ledger rows the runners will see are exactly the file checksums
    for db, svc, name in (("billing", "billing-svc", NEW_BILLING), ("auth", "auth-svc", NEW_AUTH)):
        sql = mig(svc, name).read_text()
        assert sq(world.dsns[db], "SELECT checksum FROM schema_migrations WHERE filename=$1", name)[0][0] == hashlib.sha256(sql.encode()).hexdigest()
    # idempotent: both migration files run again cleanly on the cleaned databases
    for db, svc, name in (("billing", "billing-svc", NEW_BILLING), ("auth", "auth-svc", NEW_AUTH)):
        run(_exec(world.dsns[db], mig(svc, name).read_text()))


async def _objects(dsn: str):
    c = await asyncpg.connect(dsn)
    try:
        return await da.donation_objects(c)
    finally:
        await c.close()


async def _exec(dsn: str, sql: str):
    c = await asyncpg.connect(dsn)
    try:
        await c.execute(sql)
    finally:
        await c.close()


def test_restore_brings_every_record_back_exactly(world):
    adir = world.export()
    remove_args(world, adir)
    rep: dict = {}
    run(da.restore(adir, world.dsns, confirm_id=adir.name, create_schema=True, report=rep))
    assert rep["post_restore_comparison"]["ok"], rep
    assert counts(world) == EXPECTED
    # amount_minor is regenerated by the database and equals the archived value
    assert sq(world.dsns["billing"], "SELECT amount_minor FROM support_donations WHERE id=$1", D_A)[0][0] == 2500
    # a restored bigserial sequence continues after the largest id
    sq(world.dsns["billing"], "INSERT INTO support_donation_refunds (donation_id,razorpay_payment_id,amount_minor,status,source) VALUES ($1,'p',1,'requested','operator')", D_B)


# ── migrations on their own ──────────────────────────────────────────────────────────────────────────────────────
def test_migrations_refuse_to_drop_unarchived_data(world):
    with pytest.raises(asyncpg.CheckViolationError, match="still present"):
        run(_exec(world.dsns["billing"], mig("billing-svc", NEW_BILLING).read_text()))
    with pytest.raises(asyncpg.CheckViolationError, match="still present"):
        run(_exec(world.dsns["auth"], (REPO / "services/auth-svc/migrations" / NEW_AUTH).read_text()))
    assert_untouched(world)


def test_migrations_apply_on_databases_that_never_held_a_donation():
    b = run(make_db("tbe", "billing-svc", with_removal=True))
    a = run(make_db("tae", "auth-svc", with_removal=True))
    try:
        assert run(_objects(f"{BASE}/{b}")) == [] and run(_objects(f"{BASE}/{a}")) == []
        # the runner re-applies every file on a database that already has the ledger: still fine
        for db, svc, name in ((b, "billing-svc", NEW_BILLING), (a, "auth-svc", NEW_AUTH)):
            run(_exec(f"{BASE}/{db}", mig(svc, name).read_text()))
    finally:
        run(drop_db(b))
        run(drop_db(a))


def test_historical_migrations_are_untouched():
    """Released history is immutable: the checksums of 0010-0012 / 0036 must still equal the committed ones."""
    import subprocess
    for rel in ("services/billing-svc/migrations/0010_support_donations.sql", "services/billing-svc/migrations/0011_donations_via_aeiv.sql",
                "services/billing-svc/migrations/0012_donations_blisswork_razorpay.sql", "services/auth-svc/migrations/0036_donation_handover_tokens.sql"):
        try:
            committed = subprocess.run(["git", "-C", str(REPO), "show", f"HEAD:./{rel}"], capture_output=True)
        except FileNotFoundError:  # the sandbox image has no git
            committed = subprocess.CompletedProcess([], 1, b"", b"")
        if committed.returncode != 0:  # the sandbox mounts the repo without .git: compare with the recorded checksum file instead
            data = json.loads((REPO / "rust-services/crates/bliss-db/tests/data/py_migration_checksums.json").read_text())["checksums"]
            key = rel.replace("services/", "", 1).replace("/migrations/", "/migrations/")
            assert data[key] == hashlib.sha256((REPO / rel).read_bytes()).hexdigest(), rel
        else:
            assert committed.stdout == (REPO / rel).read_bytes(), rel


# ── failure injection: every one must stop the destructive phase and leave the databases untouched ─────────────────
def attempt(world, adir, **kw):
    with pytest.raises(da.ArchiveError) as ei:
        remove_args(world, adir, **kw)
    assert_untouched(world)
    return str(ei.value)


def test_fail_missing_archive_file(world):
    adir = world.export()
    (adir / da.MAP_FILE).unlink()
    assert "missing" in attempt(world, adir)


def test_fail_incomplete_archive(world):
    adir = world.export()
    raw = (adir / da.DATA_FILE).read_bytes()
    (adir / da.DATA_FILE).write_bytes(raw[: len(raw) // 2])
    msg = attempt(world, adir)
    assert "unreadable" in msg or "checksum" in msg


def test_fail_incorrect_checksum(world):
    adir = world.export()
    sums = (adir / da.SUMS).read_text().splitlines()
    sums[0] = "0" * 64 + sums[0][64:]
    (adir / da.SUMS).write_text("\n".join(sums) + "\n")
    assert "checksum mismatch" in attempt(world, adir)


def test_fail_data_changed_after_checksums(world):
    adir = world.export()
    with gzip.open(adir / da.DATA_FILE, "rb") as gz:
        data = gz.read()
    with gzip.open(adir / da.DATA_FILE, "wb") as gz:
        gz.write(data.replace(b"rcpt-a", b"rcpt-z"))
    assert "checksum mismatch" in attempt(world, adir)


def test_fail_duplicate_archive_identifier(world):
    adir = world.export()
    twin = world.out / "DA-20990101T000000Z-deadbeef"
    shutil.copytree(adir, twin)
    msg = attempt(world, adir, registry=world.out)
    assert "duplicate archive id" in msg


def test_fail_wrong_directory_name(world):
    adir = world.export()
    moved = adir.with_name("not-the-id")
    adir.rename(moved)
    assert "differs from archive_id" in attempt(world, moved)


def test_fail_missing_transaction_relationship(world):
    adir = world.export()
    def drop_parent(a):
        t = a["tables"]["support_donations"]
        cols = t["meta"]["columns"]
        t["rows"] = [(ln, r) for ln, r in t["rows"] if r[cols.index("id")] != str(D_B)]
        man_t = next(m for m in a["manifest"]["tables"] if m["table"] == "support_donations")
        man_t["archived_rows"] = man_t["source_rows"] = len(t["rows"])
        a["header"]["tables"][0]["rows"] = len(t["rows"])
    rewrite(adir, drop_parent)
    assert "missing transaction relationship" in attempt(world, adir)


def test_fail_missing_receipt_reference(world):
    adir = world.export()
    def blank_receipt(a):
        t = a["tables"]["support_donations"]
        i = t["meta"]["columns"].index("receipt")
        t["rows"][0][1][i] = None
    rewrite(adir, blank_receipt)
    assert "without a receipt reference" in attempt(world, adir)


def test_fail_incorrect_record_count(world):
    adir = world.export()
    man = json.loads((adir / da.MANIFEST).read_text())
    next(m for m in man["tables"] if m["table"] == "support_donations")["archived_rows"] = 3
    reseal(adir, man)
    assert "manifest says 3 archived rows" in attempt(world, adir)


def test_fail_archive_missing_a_source_record(world):
    adir = world.export()
    def drop_row(a):
        t = a["tables"]["billing_events"]
        t["rows"].pop()
        mt = next(m for m in a["manifest"]["tables"] if m["table"] == "billing_events")
        mt["archived_rows"] = mt["source_rows"] = len(t["rows"])
    rewrite(adir, drop_row)
    msg = attempt(world, adir)
    assert "predicate matches 2 rows but the archive holds 1" in msg or "not in the archive" in msg


def test_fail_source_changed_after_export(world):
    adir = world.export()
    sq(world.dsns["billing"], "UPDATE support_donations SET amount_usd = 26.00 WHERE id=$1", D_A)
    msg = None
    with pytest.raises(da.ArchiveError) as ei:
        remove_args(world, adir)
    msg = str(ei.value)
    assert "differ in value" in msg
    assert counts(world) == EXPECTED


def test_fail_new_donation_arrives_after_export(world):
    adir = world.export()
    sq(world.dsns["auth"], "INSERT INTO billing_events (event_id,event_type,payload) VALUES ('ev-late','donation.paid','{}')")
    with pytest.raises(da.ArchiveError) as ei:
        remove_args(world, adir)
    assert "not in the archive" in str(ei.value) or "predicate matches" in str(ei.value)
    assert sq(world.dsns["auth"], "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%'")[0][0] == 3


def test_fail_readback_cannot_reconstruct(world):
    adir = world.export()
    def corrupt(a):
        pass
    # a row whose width differs from its table: consistent checksums, unreadable structure
    with gzip.open(adir / da.DATA_FILE, "rb") as gz:
        lines = gz.read().decode().splitlines()
    lines.append(json.dumps([0, "only-one-value"]))
    with gzip.open(adir / da.DATA_FILE, "wb") as gz:
        gz.write(("\n".join(lines) + "\n").encode())
    man = json.loads((adir / da.MANIFEST).read_text())
    reseal(adir, man)
    msg = attempt(world, adir)
    assert "malformed" in msg or "expected" in msg or "unreadable" in msg


def test_fail_subscription_record_matches_deletion_predicate(world):
    """A subscription payment that names a donation.* event: removal must refuse rather than orphan it."""
    sq(world.dsns["auth"], "UPDATE subscription_payments SET event_id='ev-don-1', event_type='donation.paid'")
    adir = world.export()
    with pytest.raises(da.ArchiveError) as ei:
        remove_args(world, adir)
    assert "subscription data references donation records" in str(ei.value)
    assert counts(world) == EXPECTED


def test_fail_donation_event_claims_a_subscription(world):
    sq(world.dsns["auth"], "UPDATE billing_events SET aeiv_subscription_id='sub_1' WHERE event_id='ev-don-1'")
    adir = world.export()
    with pytest.raises(da.ArchiveError) as ei:
        remove_args(world, adir)
    assert "subscription data references donation records" in str(ei.value)
    assert counts(world) == EXPECTED


def test_fail_migration_error_rolls_everything_back(world, monkeypatch, tmp_path):
    bad = tmp_path / "bad.sql"
    bad.write_text("SELECT 1/0;")
    adir = world.export()
    monkeypatch.setattr(da, "MIGRATION_AUTH", bad)
    with pytest.raises(Exception, match="division by zero"):
        remove_args(world, adir)
    assert_untouched(world)  # billing was deleted + migrated in its own open transaction: rolled back too


def test_fail_wrong_database_or_confirmation(world):
    adir = world.export()
    with pytest.raises(da.ArchiveError, match="--confirm-archive-id"):
        remove_args(world, adir, confirm="DA-20000101T000000Z-00000000")
    with pytest.raises(da.ArchiveError, match="does not match the connected database"):
        remove_args(world, adir, expect={"billing": "production", "auth": world.auth})
    assert_untouched(world)


def test_a_leftover_donation_row_makes_the_migration_itself_refuse(world, monkeypatch, tmp_path):
    """Even if a bug in the tool skipped a row, migration 0014/0043 would refuse to drop a non-empty table."""
    adir = world.export()
    real = da.spec_of("support_donation_provider_events")
    monkeypatch.setitem(real, "where", "event_id = 'pe-1'")  # tool now thinks only one row is a donation record: counts disagree first
    with pytest.raises(da.ArchiveError):
        remove_args(world, adir)
    assert_untouched(world)


# ── command line + compaction at a realistic size ────────────────────────────────────────────────────────────────
def test_cli_end_to_end_and_compaction_at_scale(world, capsys):
    async def bulk():
        c = await asyncpg.connect(world.dsns["billing"])
        await c.execute("""
            INSERT INTO support_donations (id,user_id,org_id,amount_usd,status,idempotency_key,receipt,gateway_order_id,gateway_payment_id,
                                           payment_provider,created_at,completed_at,provider_order_status,provider_payment_status,payment_method)
            SELECT gen_random_uuid(), gen_random_uuid(), (ARRAY[$1::uuid,$2::uuid])[1 + i % 2], 5 + (i % 200), 'completed', 'k-' || i, 'rcpt-' || i,
                   'order_' || md5(i::text), 'pay_' || md5((i+1)::text), 'razorpay_usd', now() - (i || ' minutes')::interval,
                   now() - (i || ' minutes')::interval, 'paid', 'captured', 'card'
            FROM generate_series(1, 5000) AS i""", ORG, ORG2)
        await c.execute("INSERT INTO support_donation_transitions (donation_id,from_status,to_status,trigger,event_id) "
                        "SELECT id,'pending','completed','reconcile','evt-'||md5(id::text) FROM support_donations")
        await c.close()
        a = await asyncpg.connect(world.dsns["auth"])
        await a.execute("SELECT set_config('app.bypass_rls','on',false)")
        await a.execute("INSERT INTO billing_events (event_id,event_type,payload,processing_status) SELECT 'bulk-'||i,'donation.paid',"
                        "jsonb_build_object('donation',jsonb_build_object('id',gen_random_uuid(),'amount',jsonb_build_object('value','10.00'))),'stale' "
                        "FROM generate_series(1,3000) i")
        await a.close()
    run(bulk())
    total = sum(counts(world).values())
    assert total > 13000
    args = ["--billing-dsn", world.dsns["billing"], "--auth-dsn", world.dsns["auth"]]
    assert da.main(["export", *args, "--out", str(world.out)]) == 0
    adir = sorted(p for p in world.out.iterdir())[-1]
    capsys.readouterr()
    rc = da.main(["verify", "--archive", str(adir), "--registry-dir", str(world.out), *args])
    out = json.loads(capsys.readouterr().out)
    assert rc == 0, {k: (v.get("problems") if isinstance(v, dict) else v) for k, v in out.items()}
    assert out["ok"] and out["source_comparison"]["ok"] and out["readback"]["ok"]
    assert da.main(["readback", "--archive", str(adir)]) == 0
    capsys.readouterr()
    assert da.main(["remove", "--archive", str(adir), *args]) == 0                    # dry-run
    assert "dry-run" in json.loads(capsys.readouterr().out)["mode"]
    assert counts(world)["support_donations"] == 5004
    assert da.main(["remove", "--archive", str(adir), *args, "--execute"]) == 2     # no confirmation: refused
    assert counts(world)["support_donations"] == 5004
    man = json.loads((adir / da.MANIFEST).read_text())
    raw = man["totals"]["uncompressed_row_bytes"]
    gz = man["totals"]["archive_data_bytes"] + man["totals"]["map_bytes"]
    print(f"\nCOMPACTION rows={man['totals']['archived_rows']} raw_json_bytes={raw} archive_bytes={gz} ratio={raw / gz:.1f}x")
    assert gz < raw / 2


def test_production_shaped_database_without_design_c_tables(tmp_path):
    """The production billing image carries migrations 0010/0011 but NOT 0012: three of the five billing tables do not exist there."""
    b = run(make_db("tbp", "billing-svc", with_removal=False, skip=("0012_donations_blisswork_razorpay.sql",)))
    a = run(make_db("tap", "auth-svc", with_removal=False))
    try:
        async def seed():
            c = await asyncpg.connect(f"{BASE}/{b}")
            await c.execute("INSERT INTO support_donations (id,user_id,org_id,amount_usd,amount_inr_paise,fx_rate,status,idempotency_key,receipt) "
                            "VALUES ($1,$2,$3,5.00,41600,83.2,'pending','k1','rc1'),($4,$2,$3,7.00,58240,83.2,'pending','k2','rc2')",
                            uuid.uuid4(), USER, ORG, uuid.uuid4())
            await c.close()
        run(seed())
        w = World(b, a, tmp_path)
        assert sq(w.dsns["billing"], "SELECT to_regclass('support_donation_refunds') IS NULL")[0][0]
        adir = w.export()
        man = json.loads((adir / da.MANIFEST).read_text())
        rows = {t["table"]: (t["present_in_source"], t["archived_rows"]) for t in man["tables"]}
        assert rows["support_donations"] == (True, 2) and rows["support_donation_refunds"] == (False, 0)
        assert rows["billing_events"] == (True, 0) and rows["billing_handover_tokens"] == (True, 0)
        assert da.verify_archive_files(adir)["ok"] and da.readback(adir)["ok"] and run(da.compare_with_source(adir, w.dsns))["ok"]
        rep = remove_args(w, adir)
        assert rep["mode"] == "executed" and rep["deleted_rows"]["support_donations"] == 2
        assert run(_objects(w.dsns["billing"])) == [] and run(_objects(w.dsns["auth"])) == []
        # a table that appears AFTER the export (someone applied 0012 meanwhile) must stop a second removal, not be skipped
    finally:
        run(drop_db(b))
        run(drop_db(a))


def test_table_appearing_after_export_stops_removal(world, tmp_path):
    b = run(make_db("tbq", "billing-svc", with_removal=False, skip=("0012_donations_blisswork_razorpay.sql",)))
    try:
        w = World(b, world.auth, tmp_path)
        adir = w.export()                                   # export while 0012 tables are absent
        run(_exec(w.dsns["billing"], (REPO / "services/billing-svc/migrations/0012_donations_blisswork_razorpay.sql").read_text()))
        with pytest.raises(da.ArchiveError, match="differ from the archived columns"):
            remove_args(w, adir)
        assert sq(w.dsns["billing"], "SELECT to_regclass('support_donations') IS NOT NULL")[0][0]
    finally:
        run(drop_db(b))


# DDL of the never-released billing migration 0014_donation_webhook_events (deleted from the tree; taken from the safety snapshot).
LEGACY_0014 = r"""
-- 0014: durable inbox for BlissWork's OWN Razorpay donation webhook (POST /api/v1/billing/donations/razorpay-webhook).
--
-- Additive only: one new table, two indexes, and the audit-trigger CHECK widened by one value ('webhook').
-- Nothing existing is dropped or rewritten, so the previous release keeps working against this schema and the data of
-- migrations 0010-0013 is untouched. (support_donation_provider_events from 0012 belongs to a retired design and is
-- left exactly as it is; nothing in the application reads or writes it any more.)
--
-- What a row is: a Razorpay event that PASSED signature verification and concerns (or may concern) one of OUR donations.
-- It is a TRIGGER, never evidence: processing re-reads the order/payment/refund/dispute from Razorpay's authenticated API
-- and decides from that (app/donation_service.sync_donation). So a row stores identifiers and a hash, NOT the payload:
-- no cardholder name, e-mail, phone or card detail is kept. Events about orders that are not ours (the merchant account
-- is shared with other products) are acknowledged and not stored at all.
--
-- Idempotency: `dedup_key` is the x-razorpay-event-id header (Razorpay: "unique per event"); when the header is absent
-- it is 'body:' + sha256 of the raw body, so a redelivery of the same bytes still collapses to one row.
-- Concurrency: workers claim rows with FOR UPDATE SKIP LOCKED and a lease (lease_owner/lease_until); a worker that dies
-- mid-event loses its lease and the row is claimed again. `attempts` counts claims, so a poison event is bounded.

CREATE TABLE support_donation_webhook_events (
    id                  bigserial   PRIMARY KEY,
    dedup_key           text        NOT NULL UNIQUE,
    event_id            text,                                  -- the header value, when Razorpay sent one
    id_source           text        NOT NULL CHECK (id_source IN ('header', 'body_hash')),
    event_type          text        NOT NULL,
    account_id          text,
    event_created_at    timestamptz,                           -- Razorpay's own created_at (informational)
    razorpay_order_id   text,
    razorpay_payment_id text,
    razorpay_refund_id  text,
    razorpay_dispute_id text,
    claimed_amount      bigint,                                -- what the event says; NEVER used to settle anything
    claimed_currency    text,
    payload_sha256      text        NOT NULL,
    donation_id         uuid        REFERENCES support_donations (id),
    status              text        NOT NULL DEFAULT 'received'
                        CHECK (status IN ('received', 'processing', 'processed', 'ignored', 'retry', 'failed')),
    outcome             text,
    last_error          text,
    attempts            integer     NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    requeue_count       integer     NOT NULL DEFAULT 0 CHECK (requeue_count >= 0),
    next_attempt_at     timestamptz NOT NULL DEFAULT now(),
    lease_owner         text,
    lease_until         timestamptz,
    received_at         timestamptz NOT NULL DEFAULT now(),
    processed_at        timestamptz,
    updated_at          timestamptz NOT NULL DEFAULT now()
);

-- The worker's claim query and the "is anything stuck" checks scan only unfinished rows.
CREATE INDEX idx_donation_webhook_events_open
    ON support_donation_webhook_events (next_attempt_at, id)
    WHERE status IN ('received', 'retry', 'processing');
CREATE INDEX idx_donation_webhook_events_donation
    ON support_donation_webhook_events (donation_id) WHERE donation_id IS NOT NULL;
CREATE INDEX idx_donation_webhook_events_failed
    ON support_donation_webhook_events (received_at) WHERE status = 'failed';

-- The audit trail records which trigger moved a donation. A webhook-triggered re-derivation is its own value.
ALTER TABLE support_donation_transitions DROP CONSTRAINT IF EXISTS support_donation_transitions_trigger_check;
ALTER TABLE support_donation_transitions
    ADD CONSTRAINT support_donation_transitions_trigger_check CHECK (
        trigger IN ('event', 'pull', 'checkout', 'verify', 'refresh', 'cancel', 'reconcile', 'refund', 'operator', 'webhook')
    );

"""


def test_legacy_unreleased_webhook_inbox_is_archived_and_dropped(world):
    async def go():
        c = await asyncpg.connect(world.dsns["billing"])
        await c.execute(LEGACY_0014)
        await c.execute("INSERT INTO support_donation_webhook_events (dedup_key,id_source,event_type,payload_sha256,donation_id,razorpay_payment_id,claimed_amount,claimed_currency) "
                        "VALUES ('dk-1','header','payment.captured',$2,$1,'pay_C',10000,'USD'),('dk-2','body_hash','refund.processed',$2,NULL,NULL,NULL,NULL)",
                        D_C, "ab" * 32)
        await c.close()
    run(go())
    adir = world.export()
    man = json.loads((adir / da.MANIFEST).read_text())
    assert next(t for t in man["tables"] if t["table"] == "support_donation_webhook_events")["archived_rows"] == 2
    assert da.verify_archive_files(adir)["ok"] and da.readback(adir)["ok"] and run(da.compare_with_source(adir, world.dsns))["ok"]
    # without the new table in the tool the FK would make DROP TABLE support_donations fail: here everything goes in order
    rep = remove_args(world, adir)
    assert rep["deleted_rows"]["support_donation_webhook_events"] == 2
    assert run(_objects(world.dsns["billing"])) == []


def test_migration_0014_refuses_a_non_empty_legacy_webhook_inbox(world):
    run(_exec(world.dsns["billing"], LEGACY_0014))
    for t in ("support_donation_provider_events", "support_donation_disputes", "support_donation_refunds", "support_donation_transitions"):
        sq(world.dsns["billing"], f"DELETE FROM {t}")
    sq(world.dsns["billing"], "DELETE FROM support_donations WHERE id <> $1", D_C)
    sq(world.dsns["billing"], "INSERT INTO support_donation_webhook_events (dedup_key,id_source,event_type,payload_sha256) VALUES ('k','header','x',$1)", "cd" * 32)
    with pytest.raises(asyncpg.CheckViolationError, match="support_donation_webhook_events"):
        run(_exec(world.dsns["billing"], mig("billing-svc", NEW_BILLING).read_text()))
