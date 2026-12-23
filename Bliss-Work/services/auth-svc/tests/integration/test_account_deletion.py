"""Self-service account deletion (Microsoft Store audit finding MSA-10), against a real Postgres with the real migrations,
RLS role and the real ASGI app. Only the principal is injected (the same `call` fixture the Owner-governance tests use).

World (tests/integration/owner_world.py): workspace "own" = Owner O, admins A and B, members M and N, suspended S; workspace
"oth" = X. This module adds identities (+ e-mail, display name, avatar) to every user and gives N three memberships:
active in "own", active member of workspace Y (owned by Z), suspended in "oth".
"""
from __future__ import annotations

import asyncio
import json
import uuid

import pyotp

from tests.integration.owner_world import *  # noqa: F401,F403  (fixtures: world, call, _init_crypto)
from tests.integration.owner_world import PASSWORD, _code

pytestmark = pytest.mark.integration

DELETE = "/auth/account/delete"
PREFLIGHT = "/auth/account/delete/preflight"
PHRASE = "DELETE MY ACCOUNT"
EMAIL = {k: f"{k.lower()}.person@example.test" for k in ("O", "A", "B", "M", "N", "S", "X", "Z")}


def _ok(over: dict | None = None, **kw) -> dict:
    return {"password": PASSWORD, "confirmation": PHRASE, **(over or {}), **kw}


@pytest.fixture(autouse=True)
def _no_ip_budget(monkeypatch):
    from app import rate_limit

    # The per-IP budget (rate_limit._SENSITIVE_LIMITS) would 429 a suite that hammers one route from one address; it has
    # its own test below.
    monkeypatch.delitem(rate_limit._SENSITIVE_LIMITS, ("POST", "/auth/account/delete"), raising=False)


@pytest.fixture
async def acct(world, monkeypatch):
    """`world` + identities, personal data, and N's extra memberships. Returns the World with `.ids` extended (Y, Z, NY, NX)."""
    from app.routes import account_deletion as route
    from app.routes import auth as auth_routes

    monkeypatch.setattr(route, "engine", world.engine)
    monkeypatch.setattr(auth_routes, "engine", world.engine)  # /auth/directory, /auth/users/{id}
    # `identities` is not cleared between tests (the shared fixture only clears the RLS tables), so every test gets fresh addresses.
    tag = uuid.uuid4().hex[:10]
    EMAIL.update({k: f"{k.lower()}.{tag}@example.test" for k in EMAIL})
    from crypto import cryptor

    ids = world.ids
    ids["Z"], ids["Y"] = str(uuid.uuid4()), str(uuid.uuid4())  # Z = owner of workspace Y; Y = the org id (not a user)
    ids["NY"], ids["NX"] = str(uuid.uuid4()), str(uuid.uuid4())  # N's memberships in Y and (suspended) in "oth"
    from app.security.passwords import hash_password_async

    pw = await hash_password_async(PASSWORD)
    oth = await _org_of(world, "X")
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rid = {r: (await conn.execute(text("SELECT id FROM roles WHERE name=:n"), {"n": r})).scalar() for r in ("org_admin", "member")}
        await conn.execute(text("INSERT INTO orgs (id, name, slug) VALUES (:i, 'why', :s)"), {"i": ids["Y"], "s": f"why-{ids['Y']}"})
        # Z + N's two extra memberships. users has no default for these columns we care about, so spell them out.
        for uid, org, uname, role, st in (
            (ids["Z"], ids["Y"], "Z", "org_admin", "active"),
            (ids["NY"], ids["Y"], "NY", "member", "active"),
            (ids["NX"], oth, "NX", "member", "suspended"),
        ):
            await conn.execute(
                text("INSERT INTO users (id, org_id, username, password_hash, status) VALUES (:i,:o,:u,:pw,:st)"),
                {"i": uid, "o": org, "u": uname, "pw": pw, "st": st},
            )
            await conn.execute(
                text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u,:r,:o)"), {"u": uid, "r": rid[role], "o": org}
            )
        # migration 0028: an Owner must have verified MFA
        await conn.execute(
            text("UPDATE users SET mfa_enrolled = true, mfa_enrolled_at = now(), mfa_totp_secret_enc = :s WHERE id = :u"),
            {"u": ids["Z"], "s": await cryptor().encrypt(conn, ids["Y"], pyotp.random_base32())},
        )
        await conn.execute(text("UPDATE orgs SET owner_user_id=:u WHERE id=:o"), {"u": ids["Z"], "o": ids["Y"]})

        groups = {k: [ids[k]] for k in ("O", "A", "B", "M", "S", "X", "Z")}
        groups["N"] = [ids["N"], ids["NY"], ids["NX"]]
        for name, uids in groups.items():
            iid = str(uuid.uuid4())
            await conn.execute(
                text("INSERT INTO identities (id, email_bidx, password_hash, email_verified) VALUES (:i,:b,:p,true)"),
                {"i": iid, "b": cryptor().blind_index(EMAIL[name]), "p": pw},
            )
            for uid in uids:
                org = (await conn.execute(text("SELECT org_id FROM users WHERE id=:u"), {"u": uid})).scalar()
                await conn.execute(
                    text(
                        "UPDATE users SET identity_id=:i, email_enc=:e, email_bidx=:b, display_name_enc=:d, avatar_enc=:a, "
                        "theme_prefs = CAST(:t AS jsonb) WHERE id=:u"
                    ),
                    {
                        "i": iid, "u": uid, "b": cryptor().blind_index(EMAIL[name]),
                        "e": await cryptor().encrypt(conn, str(org), EMAIL[name]),
                        "d": await cryptor().encrypt(conn, str(org), f"Person {name}"),
                        "a": await cryptor().encrypt(conn, str(org), "data:image/png;base64,AAAA"),
                        "t": json.dumps({"mode": "dark"}),
                    },
                )
        # personal artefacts that must go: backup codes, a pending reset token, invites to and by N.
        await conn.execute(
            text("INSERT INTO mfa_backup_codes (id, user_id, org_id, code_hash) VALUES (:i,:u,:o,:h)"),
            {"i": str(uuid.uuid4()), "u": ids["M"], "o": world.org_id, "h": uuid.uuid4().bytes},
        )
        await conn.execute(
            text("INSERT INTO user_tokens (id, org_id, user_id, purpose, token_hash, expires_at) VALUES (:i,:o,:u,'password_reset',:h, now()+interval '1 hour')"),
            {"i": str(uuid.uuid4()), "o": world.org_id, "u": ids["N"], "h": uuid.uuid4().bytes},
        )
        for to, by, st in ((EMAIL["N"], ids["O"], "pending"), ("someone.else@example.test", ids["N"], "pending"), (EMAIL["N"], ids["O"], "accepted")):
            await conn.execute(
                text(
                    "INSERT INTO invites (id, org_id, email, role_id, token_hash, status, invited_by, expires_at, accepted_user_id) "
                    "VALUES (:i,:o,:e,:r,:h,:s,:by, now()+interval '1 day', :acc)"
                ),
                {
                    "i": str(uuid.uuid4()), "o": world.org_id, "e": to, "r": rid["member"], "h": uuid.uuid4().bytes, "s": st, "by": by,
                    "acc": ids["N"] if st == "accepted" else None,
                },
            )
    return world


async def _org_of(world, name: str) -> str:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return str((await conn.execute(text("SELECT org_id FROM users WHERE id=:u"), {"u": world.ids[name]})).scalar())


async def _q(world, stmt: str, **params):
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        res = await conn.execute(text(stmt), params)
        return res.all() if res.returns_rows else None


async def _snapshot(world, *uids: str) -> list:
    return await _q(
        world,
        "SELECT id, username, status, display_name_enc, email_enc, email_bidx, avatar_enc, password_hash, anonymised_at "
        "FROM users WHERE id = ANY(CAST(:ids AS uuid[])) ORDER BY id",
        ids=list(uids),
    )


# ── refusals: nothing may change ─────────────────────────────────────────────
async def test_a_wrong_password_is_refused_counted_and_changes_nothing(acct, call):
    before = await _snapshot(acct, acct["N"])
    r = await call("N", "POST", DELETE, _ok(password="not-the-password"))
    assert r.status_code == 401, r.text
    assert await _snapshot(acct, acct["N"]) == before
    [row] = await _q(acct, "SELECT failed_login_count, deleted_at FROM identities WHERE email_bidx = :b", b=_bidx(EMAIL["N"]))
    assert row.failed_login_count == 1 and row.deleted_at is None  # counted toward the shared lockout


def _bidx(email: str) -> bytes:
    from crypto import cryptor

    return cryptor().blind_index(email)


async def test_repeated_wrong_passwords_lock_the_identity(acct, call):
    from app.config import settings

    last = None
    for _ in range(settings.login_max_failed_attempts + 1):
        last = await call("N", "POST", DELETE, _ok(password="nope"))
    assert last.status_code == 429 and "retry-after" in {k.lower() for k in last.headers}
    assert (await _snapshot(acct, acct["N"]))[0].anonymised_at is None


async def test_the_confirmation_phrase_is_checked_on_the_server(acct, call):
    for typed in ("delete", "DELETE", "DELETE MY ACCOUNTS", "please", "DELETE MY  ACCOUNT NOW"):
        r = await call("N", "POST", DELETE, _ok(confirmation=typed))
        assert (r.status_code, _code(r)) == (400, "ACCOUNT_DELETION_CONFIRMATION"), (typed, r.text)
    assert (await _snapshot(acct, acct["N"]))[0].anonymised_at is None


async def test_the_phrase_is_forgiving_about_case_and_spacing_only(acct, call):
    r = await call("N", "POST", DELETE, _ok(confirmation="  delete   my account "))
    assert r.status_code == 204, r.text


async def test_mfa_enrolled_needs_a_second_factor(acct, call):
    r = await call("M", "POST", DELETE, _ok())  # M is enrolled; no code sent
    assert (r.status_code, _code(r)) == (403, "ACCOUNT_DELETION_MFA_REQUIRED")
    r = await call("M", "POST", DELETE, _ok(totpCode="000000"))
    assert r.status_code == 401
    assert (await _snapshot(acct, acct["M"]))[0].anonymised_at is None


async def test_mfa_enrolled_with_a_valid_code_succeeds(acct, call):
    r = await call("M", "POST", DELETE, _ok(totpCode=pyotp.TOTP(acct.secrets["M"]).now()))
    assert r.status_code == 204, r.text
    assert (await _snapshot(acct, acct["M"]))[0].anonymised_at is not None


async def test_an_owner_of_a_workspace_with_members_must_transfer_first(acct, call):
    r = await call("O", "POST", DELETE, _ok(totpCode=pyotp.TOTP(acct.secrets["O"]).now()))
    assert (r.status_code, _code(r)) == (409, "ACCOUNT_DELETION_BLOCKED"), r.text
    body = r.json()["error"]
    assert body["details"]["reason"] == "owner_transfer_required"
    assert body["details"]["blockers"][0]["orgId"] == acct.org_id and "Transfer ownership" in body["message"]
    assert (await _snapshot(acct, acct["O"]))[0].anonymised_at is None
    assert await acct.live_tokens("O") == 1  # nothing was revoked by a refused attempt


async def test_the_only_member_of_a_workspace_must_delete_it_first(acct, call):
    lone_org, lone = str(uuid.uuid4()), str(uuid.uuid4())
    secret = await _lone_owner(acct, lone_org, lone)
    mfa = lambda: {"totpCode": pyotp.TOTP(secret).now()}  # noqa: E731 - the Owner is MFA-enrolled (migration 0028)
    r = await call(_principal(acct, lone, lone_org), "POST", DELETE, _ok(**mfa()))
    assert (r.status_code, _code(r)) == (409, "ACCOUNT_DELETION_BLOCKED")
    assert r.json()["error"]["details"]["reason"] == "sole_member"
    await _q(acct, "UPDATE orgs SET delete_requested_at = now(), purge_after = now() + interval '7 days' WHERE id = :o", o=lone_org)
    r = await call(_principal(acct, lone, lone_org), "POST", DELETE, _ok(**mfa()))
    assert r.json()["error"]["details"]["reason"] == "workspace_deletion_pending"  # the trigger forbids removing a live owner


async def test_the_last_remaining_admin_must_promote_someone_first(acct, call):
    # An org with no Owner on record (legacy) is the only place a non-owner can be the last admin.
    legacy_org, admin, member = str(uuid.uuid4()), str(uuid.uuid4()), str(uuid.uuid4())
    await _lone_owner(acct, legacy_org, admin, owner=False)
    await _lone_owner(acct, legacy_org, member, owner=False, role="member", create_org=False)
    r = await call(_principal(acct, admin, legacy_org, "org_admin"), "POST", DELETE, _ok())
    assert (r.status_code, _code(r)) == (409, "ACCOUNT_DELETION_BLOCKED")
    assert r.json()["error"]["details"]["reason"] == "last_admin"


async def test_every_blocker_is_listed_and_the_preflight_agrees(acct, call):
    r = await call("O", "GET", PREFLIGHT)
    assert r.status_code == 200, r.text
    body = r.json()
    assert body["canDelete"] is False and body["mfaRequired"] is True and body["confirmationPhrase"] == PHRASE
    assert [b["reason"] for b in body["blockers"]] == ["owner_transfer_required"]
    ok = (await call("N", "GET", PREFLIGHT)).json()
    assert ok == {"canDelete": True, "mfaRequired": False, "confirmationPhrase": PHRASE, "blockers": []}


async def test_a_platform_administrator_token_is_refused(acct, call):
    p = acct.principal("N", claim="super_admin")
    r = await call(p, "POST", DELETE, _ok())
    assert (r.status_code, _code(r)) == (403, "ACCOUNT_DELETION_NOT_ALLOWED")


async def test_a_signed_out_session_cannot_delete(acct, call):
    await _q(acct, "UPDATE refresh_tokens SET revoked = true WHERE user_id = :u", u=acct["N"])
    r = await call("N", "POST", DELETE, _ok())
    assert r.status_code == 403
    assert (await _snapshot(acct, acct["N"]))[0].anonymised_at is None


# ── the happy path: everything personal is gone, nothing else is touched ─────
async def test_success_anonymises_every_membership_and_the_identity(acct, call):
    from crypto import cryptor

    others = await _snapshot(acct, acct["O"], acct["A"], acct["M"], acct["Z"], acct["X"], acct["S"])
    old_bidx = _bidx(EMAIL["N"])
    mine = (acct["N"], acct["NY"], acct["NX"])
    r = await call("N", "POST", DELETE, _ok())
    assert r.status_code == 204, r.text
    assert "refresh_token" in r.headers.get("set-cookie", "")  # the cookie is cleared on the way out

    async with acct.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        rows = (await conn.execute(text(
            "SELECT id, org_id, username, status, email, display_name, display_name_enc, email_enc, avatar_enc, email_bidx, "
            "password_hash, mfa_enrolled, mfa_totp_secret_enc, theme_prefs, anonymised_at FROM users "
            "WHERE id = ANY(CAST(:ids AS uuid[]))"), {"ids": list(mine)})).all()
        assert len(rows) == 3  # rows survive: other people's history points at them
        for u in rows:
            org = str(u.org_id)
            assert u.status == "removed" and u.anonymised_at is not None
            assert u.username.startswith("deleted-")
            assert await cryptor().decrypt(conn, org, u.display_name_enc) == "Deleted user"
            email = await cryptor().decrypt(conn, org, u.email_enc)
            assert email.endswith("@deleted.invalid") and EMAIL["N"] not in email
            assert u.avatar_enc is None and u.email is None and u.display_name is None
            assert u.email_bidx != old_bidx and u.theme_prefs is None
            assert u.password_hash == "!account-deleted"
            assert not u.mfa_enrolled and u.mfa_totp_secret_enc is None
        assert (await conn.execute(text("SELECT count(*) FROM user_roles WHERE user_id = ANY(CAST(:i AS uuid[]))"), {"i": list(mine)})).scalar_one() == 0
        assert (await conn.execute(text("SELECT count(*) FROM user_tokens WHERE user_id = ANY(CAST(:i AS uuid[]))"), {"i": list(mine)})).scalar_one() == 0
        ident = (await conn.execute(text("SELECT email_bidx, password_hash, deleted_at, last_user_id, email_verified FROM identities WHERE id = (SELECT identity_id FROM users WHERE id=:u)"), {"u": acct["N"]})).one()
        assert ident.email_bidx != old_bidx and ident.password_hash == "!account-deleted" and ident.deleted_at is not None
        assert ident.last_user_id is None and not ident.email_verified
        # the old e-mail no longer resolves to an identity, and the old password verifies against nothing
        assert await service.identity_by_bidx(conn, old_bidx) is None
        from app.security.passwords import verify_password_async

        assert await verify_password_async(ident.password_hash, PASSWORD) is False
    # nobody else's account changed by a single byte
    assert await _snapshot(acct, acct["O"], acct["A"], acct["M"], acct["Z"], acct["X"], acct["S"]) == others


async def test_sessions_die_refresh_and_access(acct, call):
    async with acct.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        fam = str(uuid.uuid4())
        raw, _ = await service.issue_refresh_token(conn, user_id=acct["N"], family_id=fam)
        version_before = await service.authz_version_of(conn, acct["N"])
    r = await call("N", "POST", DELETE, _ok())
    assert r.status_code == 204, r.text
    async with acct.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        live = (await conn.execute(text("SELECT count(*) FROM refresh_tokens WHERE user_id = ANY(CAST(:i AS uuid[])) AND NOT revoked"), {"i": [acct["N"], acct["NY"], acct["NX"]]})).scalar_one()
        assert live == 0
        # access tokens carry the version they were minted at; the bump makes every outstanding one stale
        assert await service.authz_version_of(conn, acct["N"]) > version_before
    async with acct.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        with pytest.raises(service.RefreshError):  # a revoked family is refused, not silently rotated
            await service.rotate_refresh_token(conn, raw)


async def test_the_same_address_can_register_again_as_a_new_person(acct, call):
    old = _bidx(EMAIL["N"])
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    from fastapi import HTTPException

    async with acct.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        iid, _hash, is_new, _v = await service.resolve_or_create_identity(
            conn, old, "A-brand-new-Passw0rd!", new_identity_email_verified=False,
            already_registered_error=HTTPException(409, "exists"),
        )
        assert is_new is True  # no collision with the tombstone, and no inherited credential
        # ... and a membership with the original address's blind index can be created in the same org again
        await conn.execute(
            text("INSERT INTO users (id, org_id, username, password_hash, email_bidx, identity_id) VALUES (:i,:o,'n',:p,:b,:iid)"),
            {"i": str(uuid.uuid4()), "o": acct.org_id, "p": _hash, "b": old, "iid": iid},
        )


async def test_content_authored_by_the_user_is_not_cascaded_and_the_directory_shows_deleted_user(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    r = await call("O", "GET", "/auth/directory?includeInactive=true")
    assert r.status_code == 200, r.text
    mine = [u for u in r.json() if u["id"] == acct["N"]]
    assert len(mine) == 1  # still resolvable by id: history keeps rendering
    assert mine[0]["displayName"] == "Deleted user" and mine[0]["status"] == "removed" and mine[0]["avatarUrl"] is None
    assert EMAIL["N"] not in json.dumps(r.json())
    live = await call("O", "GET", "/auth/directory")
    assert acct["N"] not in {u["id"] for u in live.json()}  # gone from pickers and mention lists


async def test_an_admin_cannot_reactivate_a_deleted_account(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    r = await call("O", "POST", f"/auth/members/{acct['N']}/reactivate")
    assert r.status_code == 409 and "cannot be reactivated" in r.json()["error"]["message"]
    # and the database says no even to a writer that skips the application check
    with pytest.raises(Exception, match="cannot be reactivated"):
        await _q(acct, "UPDATE users SET status = 'active' WHERE id = :u", u=acct["N"])


async def test_pending_invites_by_and_to_the_user_are_neutralised(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    rows = await _q(acct, "SELECT email, status, invited_by FROM invites WHERE org_id = :o ORDER BY created_at", o=acct.org_id)
    assert len(rows) == 3
    assert all(r.status != "pending" for r in rows)  # the one by N and the one to N's address are both revoked
    assert all(EMAIL["N"] not in r.email for r in rows)
    assert {r.email for r in rows if "someone.else" in r.email} == {"someone.else@example.test"}  # a third party's address is theirs to keep


# ── events and audit ─────────────────────────────────────────────────────────
async def test_events_carry_the_lifecycle_the_old_address_and_no_other_pii(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    events = [row.payload if isinstance(row.payload, dict) else json.loads(row.payload)
              for row in await _q(acct, "SELECT payload FROM outbox WHERE payload->>'userId' = ANY(CAST(:ids AS text[])) ORDER BY created_at",
                                  ids=[acct["N"], acct["NY"], acct["NX"]])]
    by_type: dict[str, list[dict]] = {}
    for e in events:
        by_type.setdefault(e["type"], []).append(e)
    orgs = {acct.org_id, acct["Y"], await _org_of_user(acct, "NX")}
    assert {e["orgId"] for e in by_type["user.removed"]} == orgs  # the existing lifecycle event, once per membership
    assert len(by_type["user.removed"]) == 3 and len(by_type["user.anonymised"]) == 3
    assert all(e["displayName"] == "Deleted user" for e in by_type["user.anonymised"])
    [notice] = by_type["account.deleted"]
    assert notice["recipientEmail"] == EMAIL["N"] and notice["userId"] == acct["N"]
    assert notice["expiresAt"]  # the redaction job removes the address once this passes
    # the old address / name appear ONLY on the account.deleted outbox row
    rest = json.dumps([e for e in events if e["type"] != "account.deleted"])
    assert EMAIL["N"] not in rest and "Person N" not in rest


async def test_account_deleted_is_a_secret_event_so_the_address_never_reaches_kafka_and_is_redacted_later(acct, call):
    from app.events import poller
    from app.events.outbox import SECRET_EVENT_TYPES
    from app.jobs import redact_expired_secrets

    assert "account.deleted" in SECRET_EVENT_TYPES
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    [row] = await _q(acct, "SELECT id, payload FROM outbox WHERE payload->>'type' = 'account.deleted' AND payload->>'userId' = :u", u=acct["N"])
    payload = row.payload if isinstance(row.payload, dict) else json.loads(row.payload)
    on_kafka = poller._redact_for_publish(row.id, payload)
    assert "recipientEmail" not in on_kafka and on_kafka["outboxId"] == str(row.id)
    assert EMAIL["N"] not in json.dumps(on_kafka)
    # after expiresAt the redaction job removes the address from the outbox row itself (the 24 h retention bound)
    await _q(acct, "UPDATE outbox SET payload = jsonb_set(payload, '{expiresAt}', to_jsonb(to_char(now() - interval '1 hour', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'))) WHERE id = :i", i=str(row.id))
    redact_expired_secrets.engine = acct.engine
    assert await redact_expired_secrets.run() >= 1
    [after] = await _q(acct, "SELECT payload FROM outbox WHERE id = :i", i=str(row.id))
    assert EMAIL["N"] not in json.dumps(after.payload if isinstance(after.payload, dict) else json.loads(after.payload))


async def test_one_pii_free_audit_row_per_workspace(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    rows = await _q(acct, "SELECT org_id, actor_id, target, meta, action FROM audit_log WHERE action = 'account_deleted'")
    assert {str(r.org_id) for r in rows} == {acct.org_id, acct["Y"], await _org_of_user(acct, "NX")}
    for r in rows:
        assert r.meta is None  # no ip, no user agent, no name
        assert str(r.actor_id) == str(r.target) and str(r.actor_id) in (acct["N"], acct["NY"], acct["NX"])
    dump = json.dumps([[str(c) for c in r] for r in await _q(acct, "SELECT actor_id, target, meta, action FROM audit_log WHERE action IN ('account_deleted','member.removed')")])
    assert EMAIL["N"] not in dump and "Person N" not in dump
    async with acct.engine.begin() as conn:  # the hash chain still verifies after our rows
        await service.set_org_guc(conn, acct.org_id)
        assert (await service.verify_audit_chain(conn, acct.org_id))["ok"] is True


async def _org_of_user(world, key: str) -> str:
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        return str((await conn.execute(text("SELECT org_id FROM users WHERE id=:u"), {"u": world.ids[key]})).scalar())


# ── idempotence and races ────────────────────────────────────────────────────
async def test_a_repeat_submit_is_a_no_op_success(acct, call):
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    again = await call("N", "POST", DELETE, _ok(password="whatever-now"))  # credentials are not re-checked on a replay
    assert again.status_code == 204
    assert len(await _q(acct, "SELECT 1 FROM audit_log WHERE action='account_deleted' AND actor_id = :u", u=acct["N"])) == 1
    assert len(await _q(acct, "SELECT 1 FROM outbox WHERE payload->>'type' = 'account.deleted' AND payload->>'userId' = :u", u=acct["N"])) == 1


async def test_concurrent_submits_do_exactly_one_deletion(acct, call):
    a, b = await asyncio.gather(
        call("N", "POST", DELETE, _ok()), call("N", "POST", DELETE, _ok()), return_exceptions=False
    )
    assert (a.status_code, b.status_code) == (204, 204), (a.text, b.text)
    assert len(await _q(acct, "SELECT 1 FROM outbox WHERE payload->>'type' = 'account.deleted' AND payload->>'userId' = :u", u=acct["N"])) == 1
    assert len(await _q(acct, "SELECT 1 FROM audit_log WHERE action='account_deleted' AND actor_id = :u", u=acct["N"])) == 1


# ── tenancy ──────────────────────────────────────────────────────────────────
async def test_deleting_one_account_cannot_touch_another_tenant_and_tombstones_stay_inside_their_tenant(acct, call):
    x_before = await _snapshot(acct, acct["X"], acct["Z"])
    assert (await call("N", "POST", DELETE, _ok())).status_code == 204
    assert await _snapshot(acct, acct["X"], acct["Z"]) == x_before
    # Under X's tenant context the other tenant's rows (now tombstones) are not visible at all; under its own they are.
    async with acct.engine.begin() as conn:
        await service.set_org_guc(conn, acct.org_id)
        assert (await conn.execute(text("SELECT count(*) FROM users WHERE id = :u"), {"u": acct["NY"]})).scalar_one() == 0
        assert (await conn.execute(text("SELECT count(*) FROM users WHERE id = :u"), {"u": acct["N"]})).scalar_one() == 1
    # A principal of another workspace asking for the deleted member by id gets a plain "not found", not a tombstone.
    x = Principal(user_id=acct["X"], org_id=await _org_of(acct, "X"), roles=["org_admin"], username="X", sid=acct.families["X"])
    r = await call(x, "GET", f"/auth/users/{acct['N']}")
    assert r.status_code == 404


async def test_the_route_is_rate_limited_per_ip(monkeypatch):
    from app import rate_limit

    monkeypatch.undo()  # drop the autouse removal for this one assertion
    assert rate_limit._SENSITIVE_LIMITS[("POST", "/auth/account/delete")] == (5, 60)


# ── helpers for the blocker scenarios ────────────────────────────────────────
async def _lone_owner(world, org_id: str, user_id: str, *, owner: bool = True, role: str = "org_admin", create_org: bool = True) -> str:
    """One member (and Owner, unless `owner=False`) with an identity, a live session and, for an Owner, enrolled MFA. Returns
    the TOTP secret."""
    from crypto import cryptor
    from app.security.passwords import hash_password_async

    pw = await hash_password_async(PASSWORD)
    em = f"{user_id}@example.test"
    async with world.engine.begin() as conn:
        await service.set_bypass_rls(conn)
        if create_org:
            await conn.execute(text("INSERT INTO orgs (id, name, slug) VALUES (:i, 'solo', :s)"), {"i": org_id, "s": f"solo-{org_id}"})
        rid = (await conn.execute(text("SELECT id FROM roles WHERE name=:n"), {"n": role})).scalar()
        iid = str(uuid.uuid4())
        await conn.execute(text("INSERT INTO identities (id, email_bidx, password_hash, email_verified) VALUES (:i,:b,:p,true)"), {"i": iid, "b": cryptor().blind_index(em), "p": pw})
        await conn.execute(
            text("INSERT INTO users (id, org_id, username, password_hash, identity_id, email_bidx, email_enc) VALUES (:i,:o,:u,:p,:iid,:b,:e)"),
            {"i": user_id, "o": org_id, "u": f"u{user_id[:8]}", "p": pw, "iid": iid, "b": cryptor().blind_index(em), "e": await cryptor().encrypt(conn, org_id, em)},
        )
        await conn.execute(text("INSERT INTO user_roles (user_id, role_id, org_id) VALUES (:u,:r,:o)"), {"u": user_id, "r": rid, "o": org_id})
        await conn.execute(
            text("INSERT INTO refresh_tokens (id, user_id, token_hash, family_id, expires_at) VALUES (:i,:u,:h,:f, now()+interval '1 day')"),
            {"i": str(uuid.uuid4()), "u": user_id, "h": uuid.uuid4().bytes, "f": _FAMILY.setdefault(user_id, str(uuid.uuid4()))},
        )
        secret = pyotp.random_base32()
        if owner:
            await conn.execute(
                text("UPDATE users SET mfa_enrolled = true, mfa_enrolled_at = now(), mfa_totp_secret_enc = :s WHERE id = :u"),
                {"u": user_id, "s": await cryptor().encrypt(conn, org_id, secret)},
            )
            await conn.execute(text("UPDATE orgs SET owner_user_id = :u WHERE id = :o"), {"u": user_id, "o": org_id})
    return secret


_FAMILY: dict[str, str] = {}


def _principal(world, user_id: str, org_id: str, role: str = "org_admin") -> Principal:
    return Principal(user_id=user_id, org_id=org_id, roles=[role], username="x", sid=_FAMILY[user_id])
