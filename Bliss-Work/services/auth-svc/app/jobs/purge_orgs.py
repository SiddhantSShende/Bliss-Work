"""Destroy organizations whose deletion grace period has elapsed.

    python -m app.jobs.purge_orgs
    python -m app.jobs.purge_orgs --dry-run

Runs at 05:00 UTC — deliberately AFTER the 02:30 backup and after the telemetry
prune at 04:30. The backup ordering is the whole point: this job destroys data
across seven databases, so the most recent dump must predate it. If a deletion
was ever requested in error and not cancelled in time, there is a dump from
before it ran rather than one taken afterwards that faithfully records the loss.

WHY THIS IS A JOB AND NOT AN ENDPOINT
-------------------------------------
An irreversible, cross-service deletion should not be something an HTTP request
can complete. A request that times out halfway leaves nobody holding the
outcome; a job can be ordered against the backup, retried, and observed.

WHAT "PURGED" MEANS, IN TWO PARTS
---------------------------------
1. CRYPTO-SHRED — delete the org's `org_keys` row. This is the guarantee. Every
   `*_enc` column in every service becomes permanently unreadable in O(1), and
   it takes effect immediately whether or not a single consumer is running. A
   service that is down for an hour wakes up to ciphertext it can never decrypt,
   not to readable data. Read paths already tolerate this by design (see
   telemetry-svc's `_detail`, which returns None rather than 500 for an
   undecryptable blob).

2. HARD PURGE — the `org.deleted` event, which each service consumes to drop its
   own rows. This is the cleanup, and it covers what shred cannot: ids,
   timestamps, counts, and — critically — attachment BYTES ON DISK, which are
   not application-encrypted at all (messaging-svc's blob package says so
   outright: filesystem permissions are load-bearing there).

Shred first, then announce. The order matters: if the process dies between the
two, the data is already unreadable and the event is still in the outbox waiting
to be published.

THE AUDIT PROBLEM
-----------------
`audit_log` is hash-chained and lives INSIDE the org's own RLS-scoped data, so
purging an org destroys its own record of having been destroyed. Three things
mitigate that, and all three are used: the `deleted_orgs` tombstone (outside the
org, never purged), the Kafka events (which reach a separate immutable sink),
and the pre-purge backup.
"""
from __future__ import annotations

import argparse
import asyncio
import sys

from sqlalchemy import text

from crypto import cryptor

from ..db import engine
from ..events.outbox import TOPIC_AUTH, build_event, enqueue_event
from ..logging_config import log
from ..org_delete_notices import warn_expiring
from .. import service


# Auth-side deletion, in dependency order. Exposed as data rather than inlined
# so the ordering is reviewable and testable: nothing here has ON DELETE
# CASCADE, so this order is the only thing preventing a mid-purge failure on a
# dangling reference — and a half-purged org is worse than either outcome.
#
# `identities` is cleared, never deleted: one identity is the credential shared
# across every org a person belongs to.
PURGE_STATEMENTS: tuple[str, ...] = (
    "UPDATE identities SET last_user_id = NULL "
    "WHERE last_user_id IN (SELECT id FROM users WHERE org_id = :org)",
    # A person whose ONLY membership was this org is left with a login (credential hash + email blind index)
    # that can reach nothing: it is this org's member data and goes with it. An identity that still has a
    # membership in another org is shared with that org and stays. Must run before `users` is deleted.
    "DELETE FROM identities WHERE id IN "
    "(SELECT identity_id FROM users WHERE org_id = :org AND identity_id IS NOT NULL) "
    "AND NOT EXISTS (SELECT 1 FROM users o WHERE o.identity_id = identities.id AND o.org_id <> :org)",
    "DELETE FROM refresh_tokens WHERE user_id IN (SELECT id FROM users WHERE org_id = :org)",
    "DELETE FROM user_tokens WHERE user_id IN (SELECT id FROM users WHERE org_id = :org)",
    # mfa_backup_codes REFERENCES users(id) with no CASCADE, so it must be
    # removed before the final DELETE FROM users below.
    "DELETE FROM mfa_backup_codes WHERE user_id IN (SELECT id FROM users WHERE org_id = :org)",
    "DELETE FROM user_roles WHERE org_id = :org",
    # Invite routing entries are keyed by the hex token hash; remove them before the invites that name them.
    # (The `org` routing row stays: an org id and a site name, no personal data, and the placement backfill
    # would only re-create it from the retained orgs stub.)
    "DELETE FROM routing_directory WHERE key_type = 'invite' AND key_value IN "
    "(SELECT encode(token_hash, 'hex') FROM invites WHERE org_id = :org)",
    "DELETE FROM invites WHERE org_id = :org",
    "DELETE FROM invite_batches WHERE org_id = :org",
    # Subscription, billing-mirror and plan records for the org. AEIV (the merchant) keeps its own books and is
    # told through the aeiv_deletion_notices row written below; these are only our local mirror of them.
    "DELETE FROM subscription_payments WHERE org_id = :org",
    "DELETE FROM subscription_transitions WHERE org_id = :org",
    "DELETE FROM subscription_seat_requests WHERE org_id = :org",
    # NOT deleted, scrubbed: billing/events.py `_expected_after_deletion` recognises AEIV's expected echo of THIS deletion
    # (`subscription.cancelled` / `subscription.deleted`) by the recorded (org, AEIV subscription id, last event version).
    # Without that row the echo is filed as an orphan and pages the platform. Everything else on the row (customer id, plan,
    # dates, payment reference, grants) is cleared; what remains is two opaque ids and a version counter.
    "UPDATE organization_subscriptions SET aeiv_customer_id = NULL, plan_type = NULL, trial_started_at = NULL, "
    "trial_ends_at = NULL, current_period_start = NULL, current_period_end = NULL, next_billing_date = NULL, "
    "grace_ends_at = NULL, suspend_at = NULL, delete_at = NULL, last_payment_reference = NULL, "
    "complimentary_grant_id = NULL, payment_verified_subscription_id = NULL, grants_access = false, "
    "cancel_at_period_end = false, over_limit = false WHERE org_id = :org",
    "DELETE FROM billing_event_attempts WHERE org_id = :org",
    "DELETE FROM billing_events WHERE org_id = :org",
    "DELETE FROM billing_notifications WHERE org_id = :org",
    "DELETE FROM billing_handover_tokens WHERE org_id = :org",
    "DELETE FROM complimentary_grants WHERE org_id = :org",
    "DELETE FROM org_owner_assignments WHERE org_id = :org",
    "DELETE FROM feature_config_revisions WHERE org_id = :org",
    # Support-granted exemptions for the workspace or for any of its members (before `users` is deleted).
    "DELETE FROM admin_exemptions WHERE workspace_id = :org OR user_id IN (SELECT id FROM users WHERE org_id = :org)",
    # Event payloads are plaintext JSON copies of what the rows above held (names, e-mail addresses of
    # invitees, owner notice fields). Unpublished rows would announce changes to a workspace that no longer
    # exists. The `org.deleted` announcement is enqueued AFTER these statements, so it is not caught here.
    "DELETE FROM outbox WHERE payload->>'orgId' = :org",
    "SELECT audit_purge_org(CAST(:org AS uuid))",  # the only audit_log delete path (0031)
    # Last of the user-referencing deletes: everything above reaches its rows
    # THROUGH users, so removing them first would orphan those rows permanently.
    "DELETE FROM users WHERE org_id = :org",
)


async def _due(conn) -> list[tuple[str, str | None, str | None]]:
    """Orgs past their grace period and not already purged, oldest-due first.

    `FOR UPDATE SKIP LOCKED` here is scoped to this SELECT's own short
    transaction (see `run()`, which commits it immediately after) — it is a
    cheap way to leave an org a concurrent run is already mid-purge on off
    this candidate list, not the actual claim. The real claim happens in
    `purge_one()`, which re-takes `FOR UPDATE SKIP LOCKED` on just that one
    org's row inside its own per-org transaction; that lock, not this one, is
    what stops two overlapping runs from purging the same org twice.
    """
    rows = (
        await conn.execute(
            text(
                """
                SELECT id, slug, delete_requested_by
                  FROM orgs
                 WHERE deleted_at IS NULL
                   AND purge_after IS NOT NULL
                   AND purge_after <= now()
                 ORDER BY purge_after
                 FOR UPDATE SKIP LOCKED
                """
            )
        )
    ).all()
    return [(str(r.id), r.slug, str(r.delete_requested_by) if r.delete_requested_by else None) for r in rows]


async def purge_one(conn, org_id: str, slug: str | None, requested_by: str | None) -> None:
    """Destroy one org's auth-side data and announce it. Caller owns the tx."""
    # Re-read under the row lock. A cancel that committed between _due() and
    # here must win: this job and POST /auth/org/delete/cancel genuinely race in
    # the final moments before purge_after, and the row is the arbiter.
    #
    # FOR UPDATE SKIP LOCKED: each org now purges in its own transaction (see
    # run()), so this lock — not _due()'s, long released by the time we get
    # here — is what stops two overlapping runs from purging the same org
    # twice. SKIP LOCKED means an org another run already claimed is silently
    # left to that run rather than waited on.
    still_due = (
        await conn.execute(
            text(
                "SELECT 1 FROM orgs WHERE id = :org AND deleted_at IS NULL "
                "AND purge_after IS NOT NULL AND purge_after <= now() "
                "FOR UPDATE SKIP LOCKED"
            ),
            {"org": org_id},
        )
    ).first()
    if still_due is None:
        log.info("org_purge_skipped_cancelled", org_id=org_id)
        return

    # Tombstone FIRST, while we still know the slug and the requester — after
    # the delete below there is nothing left to read them from.
    await conn.execute(
        text(
            "INSERT INTO deleted_orgs (org_id, slug, requested_by, requested_at) "
            "SELECT id, slug, delete_requested_by, delete_requested_at FROM orgs WHERE id = :org "
            "ON CONFLICT (org_id) DO NOTHING"
        ),
        {"org": org_id},
    )

    # Mark deleted BEFORE destroying anything, not after. Migration 0027's owner
    # and audit-log guards refuse to touch a live org's owner, roles, user rows or
    # audit entries; `deleted_at` is the state that lifts them, and the database
    # itself only lets it be set once the requested deletion's grace period has
    # elapsed (orgs_deleted_guard). The row stays as a stub carrying deleted_at so
    # a stale JWT resolves to "this workspace is gone" rather than to nothing,
    # which is the difference between a clear error and a 500.
    await conn.execute(
        text(
            "UPDATE orgs SET deleted_at = now(), name = '(deleted)', "
            "delete_requested_by = NULL WHERE id = :org"
        ),
        {"org": org_id},
    )

    # Crypto-shred. Everything encrypted for this org is now unrecoverable,
    # everywhere, regardless of what the rest of this transaction does.
    await conn.execute(text("DELETE FROM org_keys WHERE org_id = :org"), {"org": org_id})

    # Auth-side hard purge. `identities` is NOT deleted — one identity spans
    # every org a person belongs to, and destroying it here would lock them out
    # of workspaces this org has no say over. Rows pointing INTO this org are
    # cleared instead.
    # Tell AEIV (it owns the Razorpay subscription): a durable, retried notice written in THIS transaction, delivered by
    # billing-sync (app/billing/aeiv_deletion_notice.py). Both deletion paths come through here. It MUST be queued before
    # the statements below: whether AEIV has ever heard of the org is decided from the subscription / billing rows they delete.
    from ..billing import aeiv_deletion_notice  # late: keeps this module importable without the billing package

    await aeiv_deletion_notice.enqueue(conn, org_id)

    for stmt in PURGE_STATEMENTS:
        await conn.execute(text(stmt), {"org": org_id})

    # Announce last, in the SAME transaction, so the event and the shred commit
    # together — no window where consumers purge an org that then rolls back.
    await enqueue_event(
        conn,
        topic=TOPIC_AUTH,
        kafka_key=org_id,
        event=build_event("org.deleted", org_id, slug=slug),
    )
    log.warning("org_purged", org_id=org_id, slug=slug, requested_by=requested_by)


async def run(dry_run: bool = False) -> int:
    """Returns the number of orgs purged (or that would be, when dry).

    Each due org is purged in its OWN transaction, not one shared transaction
    for the whole batch. Otherwise a single org failing partway (this has
    happened: an FK from a table not yet added to PURGE_STATEMENTS) rolls back
    every org already purged earlier in the same run — and since the next run
    reselects the identical list in the identical order, everything behind the
    failing org in purge_after order never gets purged, silently, forever. A
    shared transaction also holds _due()'s row locks for the whole batch, so a
    concurrent /org/delete, /org/delete/cancel or /org/mfa request for ANY due
    org blocks until the whole run finishes rather than just its own org.
    """
    # Tell Owners whose grace period ends soon (once each). Runs first so an
    # unrelated purge failure below never costs anyone their warning.
    try:
        warned = await warn_expiring(dry_run=dry_run)
        if warned:
            log.info("org_delete_expiring_warned", orgs=warned, dry_run=dry_run)
    except Exception:  # noqa: BLE001 - a notice failure must not block erasure that is due
        log.exception("org_delete_expiring_failed")
    async with engine.begin() as conn:
        await service.set_bypass_rls(conn)
        due = await _due(conn)
    if not due:
        log.info("org_purge_nothing_due")
        return 0
    if dry_run:
        for org_id, slug, _ in due:
            log.info("org_purge_would_purge", org_id=org_id, slug=slug)
        return len(due)

    purged = 0
    for org_id, slug, requested_by in due:
        try:
            async with engine.begin() as conn:
                await service.set_bypass_rls(conn)
                await purge_one(conn, org_id, slug, requested_by)
            # org_keys is committed-gone now — drop this process's cached
            # plaintext DEK for the org too, or it stays decryptable from
            # memory until data_dek_cache_ttl_seconds expires despite the
            # crypto-shred.
            cryptor().purge_org(org_id)
            purged += 1
        except Exception:
            # Log and move on to the next due org rather than aborting the
            # whole run: one org's failure must not undo the orgs already
            # purged before it, nor block the orgs still due after it.
            log.exception("org_purge_failed", org_id=org_id, slug=slug)
    return purged


def main() -> None:
    ap = argparse.ArgumentParser(description="Purge organizations past their deletion grace period.")
    ap.add_argument("--dry-run", action="store_true", help="report what would be purged, delete nothing")
    args = ap.parse_args()
    try:
        count = asyncio.run(run(dry_run=args.dry_run))
    except Exception:
        # Non-zero so the systemd unit / CronJob goes red. A swallowed failure
        # here is indistinguishable from "nothing was due", and the difference
        # matters: one means the erasure request was honoured and the other
        # means it silently was not.
        log.exception("org_purge_failed")
        sys.exit(1)
    print(f"{'would purge' if args.dry_run else 'purged'}: {count} org(s)")


if __name__ == "__main__":
    main()
