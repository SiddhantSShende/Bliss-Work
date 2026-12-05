#!/usr/bin/env python3
"""Archive, verify, remove and (if ever needed) restore BlissWork's historical donation data.

BlissWork no longer supports donations. The rows that earlier designs (migrations billing 0010/0011/0012, auth 0036) left
behind are personal / financial history and are NEVER destroyed: they are first written to one compact, checksummed,
self-describing archive, that archive is verified independently against the source, and only then does `remove` delete the
operational copies (and let the forward migrations billing 0014 / auth 0043 drop the now-empty donation schema).

    inventory   read-only: counts, sizes, date ranges, relationships (no row values are printed)
    export      read-only on the database: write a new archive directory
    verify      archive self-integrity + (with DSNs) row-for-row comparison against the source + read-back
    readback    archive only: reconstruct every record in an isolated in-memory SQLite database and check relationships
    remove      GATED, destructive: re-verifies inside one transaction, deletes exactly the archived rows, applies the
                forward migration and records it. Dry-run unless --execute AND --confirm-archive-id AND --expect-database
    restore     load an archive back into (re-created) tables and re-verify it (rollback path)

Requires Python >= 3.11 and asyncpg. Nothing here prints donor or payment values: only counts, ids of archives and hashes.
"""
from __future__ import annotations

import argparse
import asyncio
import datetime as dt
import gzip
import hashlib
import io
import json
import os
import re
import sqlite3
import sys
from decimal import Decimal
from pathlib import Path
from typing import Any, Iterable

TOOL_NAME = "blisswork-donation-archive"
TOOL_VERSION = "1.0.0"
FORMAT = "blisswork-donation-archive"
FORMAT_VERSION = 1
DATA_FILE = "donation_archive.jsonl.gz"
MAP_FILE = "source_to_archive_map.jsonl.gz"
MANIFEST = "manifest.json"
DICTIONARY_MD = "DATA_DICTIONARY.md"
DICTIONARY_JSON = "data_dictionary.json"
SUMS = "SHA256SUMS"
MAP_DIGEST_CHARS = 16  # the map keeps a 64-bit prefix of each row digest; the full SHA-256 of every row is recomputable from the data file
ARCHIVE_ID_RE = re.compile(r"^DA-\d{8}T\d{6}Z-[0-9a-f]{8}$")

REPO = Path(__file__).resolve().parents[2]
# Deliberately NOT in migrations/: billing-svc's boot-time runner would crash-loop on it while donation rows exist
# (2026-12-05 prod rollback). This tool applies it, and records the ledger row, after `remove` has emptied the tables.
MIGRATION_BILLING = REPO / "services/billing-svc/migrations-deferred/0014_remove_donation_schema.sql"
MIGRATION_AUTH = REPO / "services/auth-svc/migrations/0043_remove_donation_schema.sql"
SCHEMA_FILES_BILLING = [REPO / f"services/billing-svc/migrations/{n}" for n in (
    "0010_support_donations.sql", "0011_donations_via_aeiv.sql", "0012_donations_blisswork_razorpay.sql")]


class ArchiveError(Exception):
    """Anything that must stop the destructive phase."""


# ── what is a donation record ─────────────────────────────────────────────────────────────────────────────────────
# (db, table, primary key, exact discriminator or None = every row of a donation-only table, date column, sensitivity)
TABLES: list[dict[str, Any]] = [
    {"db": "billing", "table": "support_donations", "pk": ["id"], "where": None, "date": "created_at", "sens": "personal+financial",
     "note": "Design A (0010), B (0011), C (0012): one row per donation"},
    {"db": "billing", "table": "support_donation_transitions", "pk": ["id"], "where": None, "date": "at", "sens": "financial",
     "note": "audit trail of every status/refund change"},
    {"db": "billing", "table": "support_donation_refunds", "pk": ["id"], "where": None, "date": "created_at", "sens": "financial",
     "note": "Design C refunds (0012)"},
    {"db": "billing", "table": "support_donation_disputes", "pk": ["id"], "where": None, "date": "opened_at", "sens": "financial",
     "note": "Design C disputes (0012)"},
    {"db": "billing", "table": "support_donation_provider_events", "pk": ["event_id"], "where": None, "date": "received_at",
     "sens": "financial", "note": "Design C provider-event idempotency/reconciliation evidence (0012)"},
    {"db": "billing", "table": "support_donation_webhook_events", "pk": ["id"], "where": None, "date": "received_at", "sens": "financial",
     "note": "Design C webhook inbox of the never-released migration 0014 (may exist in dev/staging/test databases only)"},
    {"db": "auth", "table": "billing_events", "pk": ["event_id"], "where": "event_type LIKE 'donation.%'", "date": "received_at",
     "sens": "financial", "note": "SHARED inbox: only AEIV donation.* events (Design B); subscription events are never matched"},
    {"db": "auth", "table": "billing_handover_tokens", "pk": ["jti"], "where": "purpose = 'donation'", "date": "created_at",
     "sens": "ordinary metadata", "note": "SHARED: only purpose='donation' hand-over tokens (0036); checkout/manage rows are never matched"},
]
# parent relationships that must resolve INSIDE the archive: (child, child col, parent, parent col, nullable)
RELATIONS = [
    ("support_donation_transitions", "donation_id", "support_donations", "id", False),
    ("support_donation_refunds", "donation_id", "support_donations", "id", False),
    ("support_donation_disputes", "donation_id", "support_donations", "id", False),
    ("support_donation_provider_events", "donation_id", "support_donations", "id", True),
    ("support_donation_webhook_events", "donation_id", "support_donations", "id", True),
]
# columns that are GENERATED by the database (derived, archived for completeness, never re-inserted)
GENERATED = {("support_donations", "amount_minor")}
# tables the removal must leave exactly as they were (besides the exact donation predicate)
BILLING_TABLES_EXCLUDED_FROM_DIGEST = {"schema_migrations"} | {t["table"] for t in TABLES if t["db"] == "billing"}
AUTH_TABLES_EXCLUDED_FROM_DIGEST = {"schema_migrations"}
SESSION_SETTINGS = ["SET TimeZone = 'UTC'", "SET DateStyle = 'ISO, MDY'", "SET extra_float_digits = 3",
                    "SET IntervalStyle = 'iso_8601'", "SET bytea_output = 'hex'"]

FIELD_NOTES: dict[tuple[str, str], str] = {
    ("support_donations", "id"): "Donation id (uuid), the original primary key.",
    ("support_donations", "user_id"): "Donor user id (personal reference).",
    ("support_donations", "org_id"): "Donor's organisation id.",
    ("support_donations", "amount_usd"): "Donated amount in USD, numeric(12,2), exactly as stored (string, no rounding).",
    ("support_donations", "amount_inr_paise"): "Design A only: INR amount in paise; NULL for later designs.",
    ("support_donations", "fx_rate"): "Design A only: USD->INR rate used; NULL for later designs.",
    ("support_donations", "status"): "pending|processing|completed|failed|cancelled|partially_refunded|refunded|disputed.",
    ("support_donations", "idempotency_key"): "Client idempotency key, unique per (org_id, user_id).",
    ("support_donations", "receipt"): "Receipt reference shown to the donor; unique.",
    ("support_donations", "gateway_order_id"): "Razorpay order id (Design A / C).",
    ("support_donations", "gateway_payment_id"): "Razorpay payment id (Design A / C).",
    ("support_donations", "created_at"): "Creation instant (timestamptz, written in UTC, microsecond precision).",
    ("support_donations", "completed_at"): "Instant the donation completed.",
    ("support_donations", "payment_provider"): "razorpay (Design A) | aeiv (Design B) | razorpay_usd (Design C).",
    ("support_donations", "currency"): "ISO currency of the donation (USD for B and C).",
    ("support_donations", "amount_minor"): "GENERATED: (amount_usd*100)::bigint minor units; archived for completeness, recomputed on restore.",
    ("support_donations", "aeiv_order_id"): "AEIV order reference (Design B).",
    ("support_donations", "aeiv_version"): "Highest AEIV snapshot version applied (Design B).",
    ("support_donations", "payment_reference"): "Razorpay payment id as AEIV reported it (Design B).",
    ("support_donations", "amount_refunded_minor"): "Cumulative refunded amount, minor units.",
    ("support_donations", "updated_at"): "Last update instant.",
    ("support_donations", "last_synced_at"): "Last AEIV sync instant (Design B).",
    ("support_donations", "order_created_at"): "Razorpay order creation instant (Design C).",
    ("support_donations", "provider_order_status"): "Razorpay order.status last seen (Design C).",
    ("support_donations", "provider_payment_status"): "Razorpay payment.status last seen (Design C).",
    ("support_donations", "payment_method"): "Payment method reported by Razorpay (Design C).",
    ("support_donations", "failure_code"): "Sanitised failure code (Design C).",
    ("support_donations", "failure_reason"): "Sanitised failure reason (Design C).",
    ("support_donations", "dispute_status"): "Summary of the disputes table (Design C).",
    ("support_donations", "status_before_dispute"): "Status restored if a dispute is won/closed (Design C).",
    ("support_donations", "last_reconciled_at"): "Last reconciliation instant (Design C).",
    ("support_donations", "reconcile_attempts"): "Reconciliation attempts (Design C).",
    ("support_donations", "anomaly"): "Amount/currency/order mismatch note needing a person (Design C).",
    ("support_donation_transitions", "id"): "Transition id (bigserial), original primary key.",
    ("support_donation_transitions", "donation_id"): "-> support_donations.id.",
    ("support_donation_transitions", "from_status"): "Status before the change.",
    ("support_donation_transitions", "to_status"): "Status after the change.",
    ("support_donation_transitions", "amount_refunded_minor"): "Cumulative refunded minor units after the change.",
    ("support_donation_transitions", "trigger"): "event|pull|checkout|verify|refresh|cancel|reconcile|refund|operator.",
    ("support_donation_transitions", "event_id"): "Provider/AEIV event id that caused the change.",
    ("support_donation_transitions", "aeiv_version"): "AEIV snapshot version it came from.",
    ("support_donation_transitions", "at"): "Instant of the change.",
    ("support_donation_transitions", "razorpay_payment_id"): "Razorpay payment id involved (Design C).",
    ("support_donation_transitions", "provider_status"): "Provider's own status word (Design C).",
    ("support_donation_transitions", "actor_user_id"): "Operator who caused it (personal reference).",
    ("support_donation_transitions", "note"): "Free-text note.",
    ("support_donation_refunds", "id"): "Refund id (bigserial), original primary key.",
    ("support_donation_refunds", "donation_id"): "-> support_donations.id.",
    ("support_donation_refunds", "razorpay_refund_id"): "Razorpay refund id (NULL while not yet at Razorpay).",
    ("support_donation_refunds", "razorpay_payment_id"): "The ORIGINAL payment the refund belongs to.",
    ("support_donation_refunds", "amount_minor"): "Refund amount in minor units.",
    ("support_donation_refunds", "status"): "requested|pending|processed|failed.",
    ("support_donation_refunds", "source"): "operator|provider.",
    ("support_donation_refunds", "idempotency_key"): "Operator idempotency key.",
    ("support_donation_refunds", "requested_by"): "Operator user id (personal reference).",
    ("support_donation_refunds", "reason"): "Free-text reason.",
    ("support_donation_refunds", "created_at"): "Creation instant.",
    ("support_donation_refunds", "updated_at"): "Update instant.",
    ("support_donation_refunds", "processed_at"): "Instant Razorpay processed it.",
    ("support_donation_disputes", "id"): "Dispute id (bigserial), original primary key.",
    ("support_donation_disputes", "donation_id"): "-> support_donations.id.",
    ("support_donation_disputes", "razorpay_dispute_id"): "Razorpay dispute id.",
    ("support_donation_disputes", "razorpay_payment_id"): "Disputed Razorpay payment id.",
    ("support_donation_disputes", "status"): "open|won|lost|closed.",
    ("support_donation_disputes", "provider_status"): "Razorpay's own dispute status word.",
    ("support_donation_disputes", "amount_minor"): "Disputed amount, minor units.",
    ("support_donation_disputes", "reason_code"): "Dispute reason code.",
    ("support_donation_disputes", "phase"): "Dispute phase.",
    ("support_donation_disputes", "opened_at"): "Opened instant.",
    ("support_donation_disputes", "closed_at"): "Closed instant.",
    ("support_donation_disputes", "last_event_id"): "Last provider event id.",
    ("support_donation_disputes", "updated_at"): "Update instant.",
    ("support_donation_provider_events", "event_id"): "AEIV envelope id exactly as delivered (primary key).",
    ("support_donation_provider_events", "source"): "Event source (aeiv).",
    ("support_donation_provider_events", "event_type"): "donation.paid|partially_refunded|refunded|disputed.",
    ("support_donation_provider_events", "status"): "received|processed|ignored|retry|failed.",
    ("support_donation_provider_events", "donation_id"): "-> support_donations.id (nullable).",
    ("support_donation_provider_events", "razorpay_order_id"): "Razorpay order id named by the event.",
    ("support_donation_provider_events", "razorpay_payment_id"): "Razorpay payment id named by the event.",
    ("support_donation_provider_events", "hints"): "Sanitised hints from the event (JSON).",
    ("support_donation_provider_events", "outcome"): "What independent verification concluded.",
    ("support_donation_provider_events", "last_error"): "Last processing error.",
    ("support_donation_provider_events", "attempts"): "Processing attempts.",
    ("support_donation_provider_events", "received_at"): "Receipt instant.",
    ("support_donation_provider_events", "processed_at"): "Processing instant.",
    ("support_donation_webhook_events", "id"): 'Event id (bigserial), original primary key.',
    ("support_donation_webhook_events", "dedup_key"): 'Deduplication key (unique).',
    ("support_donation_webhook_events", "event_id"): 'Provider event header value, when sent.',
    ("support_donation_webhook_events", "id_source"): 'header|body_hash.',
    ("support_donation_webhook_events", "event_type"): 'Razorpay event type.',
    ("support_donation_webhook_events", "account_id"): 'Razorpay account id.',
    ("support_donation_webhook_events", "event_created_at"): "Razorpay's own created_at.",
    ("support_donation_webhook_events", "razorpay_order_id"): 'Order id named by the event.',
    ("support_donation_webhook_events", "razorpay_payment_id"): 'Payment id named by the event.',
    ("support_donation_webhook_events", "razorpay_refund_id"): 'Refund id named by the event.',
    ("support_donation_webhook_events", "razorpay_dispute_id"): 'Dispute id named by the event.',
    ("support_donation_webhook_events", "claimed_amount"): 'Amount the event claimed (never used to settle anything), minor units.',
    ("support_donation_webhook_events", "claimed_currency"): 'Currency the event claimed.',
    ("support_donation_webhook_events", "payload_sha256"): 'SHA-256 of the received payload.',
    ("support_donation_webhook_events", "donation_id"): '-> support_donations.id (nullable).',
    ("support_donation_webhook_events", "status"): 'received|processing|processed|ignored|retry|failed.',
    ("support_donation_webhook_events", "outcome"): 'Processing outcome.',
    ("support_donation_webhook_events", "last_error"): 'Last processing error.',
    ("support_donation_webhook_events", "attempts"): 'Processing attempts.',
    ("support_donation_webhook_events", "requeue_count"): 'Requeue count.',
    ("support_donation_webhook_events", "next_attempt_at"): 'Next attempt instant.',
    ("support_donation_webhook_events", "lease_owner"): 'Worker lease owner.',
    ("support_donation_webhook_events", "lease_until"): 'Worker lease expiry.',
    ("support_donation_webhook_events", "received_at"): 'Receipt instant.',
    ("support_donation_webhook_events", "processed_at"): 'Processing instant.',
    ("support_donation_webhook_events", "updated_at"): 'Update instant.',
    ("billing_events", "event_id"): "AEIV event id (primary key). Only rows with event_type LIKE 'donation.%' are archived.",
    ("billing_events", "org_id"): "Organisation id (NULL when orphaned).",
    ("billing_events", "organization_ref"): "AEIV's organisation reference.",
    ("billing_events", "aeiv_subscription_id"): "AEIV subscription id the event named (normally NULL for donations).",
    ("billing_events", "event_type"): "donation.paid|partially_refunded|refunded|disputed.",
    ("billing_events", "version"): "AEIV snapshot version.",
    ("billing_events", "payload"): "Full signed-event payload (JSON; may hold personal and payment references).",
    ("billing_events", "signature_status"): "verified|pulled.",
    ("billing_events", "processing_status"): "received|processed|stale|conflict|orphaned|failed.",
    ("billing_events", "retry_count"): "Processing retries.",
    ("billing_events", "received_at"): "Receipt instant.",
    ("billing_events", "processed_at"): "Processing instant.",
    ("billing_events", "next_retry_at"): "Next retry instant.",
    ("billing_events", "error"): "Last processing error.",
    ("billing_handover_tokens", "jti"): "Hand-over token id (primary key).",
    ("billing_handover_tokens", "org_id"): "Organisation id.",
    ("billing_handover_tokens", "admin_id"): "Minting user id (personal reference).",
    ("billing_handover_tokens", "purpose"): "Always 'donation' for archived rows.",
    ("billing_handover_tokens", "created_at"): "Minting instant.",
    ("billing_handover_tokens", "donation_id"): "Donation the token was minted for (-> support_donations.id in the billing database).",
}


# ── tiny helpers ──────────────────────────────────────────────────────────────────────────────────────────────────
def sha256_bytes(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def sha256_file(p: Path) -> str:
    h = hashlib.sha256()
    with p.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def canon(value: Any) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def row_digest(values: list[Any]) -> str:
    return sha256_bytes(canon(values).encode("utf-8"))


def digest_of(row_digests: Iterable[str]) -> str:
    """Order-independent digest of a table: sha256 over the sorted per-row digests."""
    h = hashlib.sha256()
    for d in sorted(row_digests):
        h.update(d.encode())
    return h.hexdigest()


def now_utc() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc)


def qi(name: str) -> str:
    return '"' + name.replace('"', '""') + '"'


def spec_of(table: str) -> dict[str, Any]:
    return next(t for t in TABLES if t["table"] == table)


def table_sql(spec: dict[str, Any]) -> str:
    sql = f"public.{qi(spec['table'])}"
    return sql


def where_sql(spec: dict[str, Any]) -> str:
    return f" WHERE {spec['where']}" if spec["where"] else ""


def pk_text(spec: dict[str, Any], cols: list[str], values: list[Any]) -> str:
    return "|".join(str(values[cols.index(c)]) for c in spec["pk"])


# ── value coding: PostgreSQL's own text output, typed ─────────────────────────────────────────────────────────────
INT_TYPES = {"smallint", "integer", "bigint"}


def kind_of(pg_type: str) -> str:
    if pg_type in INT_TYPES:
        return "int"
    if pg_type == "boolean":
        return "bool"
    if pg_type in ("json", "jsonb"):
        return "json"
    return "text"


def encode_value(kind: str, text: str | None) -> Any:
    """text = PostgreSQL's text output (session pinned to UTC / ISO). Lossless by construction."""
    if text is None:
        return None
    if kind == "int":
        return int(text)
    if kind == "bool":
        return text == "true"
    if kind == "json":
        try:
            parsed = json.loads(text)
            if json.dumps(parsed, separators=(", ", ": "), ensure_ascii=False) == text:
                return parsed
        except ValueError:
            pass
        return {"$json_text": text}  # exact text kept when a re-serialisation would not be byte-identical
    return text


def decode_json_cell(v: Any) -> Any:
    return v["$json_text"] if isinstance(v, dict) and set(v) == {"$json_text"} else v


# ── database access (asyncpg, imported lazily so `readback`/`verify` of an archive work without it) ─────────────────
async def connect(dsn: str, *, bypass_rls: bool):
    import asyncpg  # noqa: PLC0415
    conn = await asyncpg.connect(dsn, timeout=15, server_settings={"application_name": TOOL_NAME})
    for s in SESSION_SETTINGS:
        await conn.execute(s)
    await conn.execute("SET default_transaction_read_only = on")  # every read-only command; `remove` lifts it explicitly
    return conn


async def table_exists(conn, table: str) -> bool:
    return bool(await conn.fetchval("SELECT to_regclass($1) IS NOT NULL", f"public.{qi(table)}"))


async def column_meta(conn, table: str) -> list[dict[str, Any]]:
    rows = await conn.fetch(
        "SELECT column_name, data_type, udt_name, is_nullable, is_generated, ordinal_position "
        "FROM information_schema.columns WHERE table_schema = 'public' AND table_name = $1 ORDER BY ordinal_position", table)
    return [{"name": r["column_name"], "pg_type": r["data_type"] if r["data_type"] != "ARRAY" else "ARRAY",
             "udt": r["udt_name"], "nullable": r["is_nullable"] == "YES", "generated": r["is_generated"] == "ALWAYS"} for r in rows]


async def begin_ro(conn):
    tr = conn.transaction(isolation="repeatable_read", readonly=True)
    await tr.start()
    await conn.execute("SELECT set_config('app.bypass_rls', 'on', true)")  # RLS tables: the tool must see every org's rows
    return tr


async def fetch_text_rows(conn, spec: dict[str, Any], cols: list[str]) -> list[list[str | None]]:
    sel = ", ".join(f"{qi(c)}::text" for c in cols)
    order = ", ".join(qi(c) for c in spec["pk"])
    rows = await conn.fetch(f"SELECT {sel} FROM {table_sql(spec)}{where_sql(spec)} ORDER BY {order}")
    return [list(r.values()) for r in rows]


# ── inventory ─────────────────────────────────────────────────────────────────────────────────────────────────────
async def inventory(dsns: dict[str, str]) -> dict[str, Any]:
    out: dict[str, Any] = {"generated_utc": now_utc().isoformat(), "sources": []}
    for db, dsn in dsns.items():
        conn = await connect(dsn, bypass_rls=True)
        try:
            tr = await begin_ro(conn)
            dbname = await conn.fetchval("SELECT current_database()")
            for spec in [t for t in TABLES if t["db"] == db]:
                entry: dict[str, Any] = {"database": dbname, "db": db, "table": spec["table"], "predicate": spec["where"] or "(whole table)",
                                         "sensitivity": spec["sens"], "note": spec["note"]}
                if not await table_exists(conn, spec["table"]):
                    entry.update(exists=False, rows=0)
                    out["sources"].append(entry)
                    continue
                cols = await column_meta(conn, spec["table"])
                has_date = any(c["name"] == spec["date"] for c in cols)
                dq = f", min({qi(spec['date'])})::text AS lo, max({qi(spec['date'])})::text AS hi" if has_date else ""
                r = await conn.fetchrow(f"SELECT count(*) AS n, coalesce(sum(pg_column_size(t.*)),0)::bigint AS bytes{dq} "
                                        f"FROM {table_sql(spec)} t{where_sql(spec)}")
                total = await conn.fetchval(f"SELECT count(*) FROM {table_sql(spec)}")
                entry.update(exists=True, rows=r["n"], table_rows_total=total, bytes_logical=r["bytes"],
                             earliest=r["lo"] if has_date else None, latest=r["hi"] if has_date else None,
                             columns=[c["name"] for c in cols])
                fks = await conn.fetch(
                    "SELECT conname, pg_get_constraintdef(oid) AS def FROM pg_constraint WHERE contype = 'f' AND conrelid = $1::regclass",
                    f"public.{qi(spec['table'])}")
                entry["foreign_keys"] = [dict(f) for f in fks]
                out["sources"].append(entry)
            out.setdefault("possible_other_references", {})[db] = await other_references(conn)
            await tr.rollback()
        finally:
            await conn.close()
    return out


async def other_references(conn) -> dict[str, int]:
    """Counts only. Rows that merely MENTION donations in generic tables; reported for the audit, never deleted by `remove`
    (no reliable discriminator: nothing in the code wrote them)."""
    probes = [("audit_log", "action"), ("admin_audit_log", "action"), ("billing_notifications", "kind"), ("outbox", "topic"),
              ("outbox", "payload::text"), ("admin_alerts", "type")]
    out: dict[str, int] = {}
    for table, col in probes:
        if await table_exists(conn, table):
            out[f"{table}.{col}"] = await conn.fetchval(f"SELECT count(*) FROM public.{qi(table)} WHERE {col} ILIKE '%donat%'")
    return out


# ── export ────────────────────────────────────────────────────────────────────────────────────────────────────────
async def read_source(dsns: dict[str, str]) -> dict[str, Any]:
    """One consistent snapshot per database (REPEATABLE READ, read-only). Returns metadata + text rows per table."""
    result: dict[str, Any] = {"tables": {}, "databases": {}}
    for db, dsn in dsns.items():
        conn = await connect(dsn, bypass_rls=True)
        try:
            tr = await begin_ro(conn)
            result["databases"][db] = {"name": await conn.fetchval("SELECT current_database()"),
                                       "server_version": await conn.fetchval("SHOW server_version")}
            for spec in [t for t in TABLES if t["db"] == db]:
                if not await table_exists(conn, spec["table"]):
                    result["tables"][spec["table"]] = {"spec": spec, "present": False, "columns": [], "rows": []}
                    continue
                meta = await column_meta(conn, spec["table"])
                cols = [c["name"] for c in meta]
                rows = await fetch_text_rows(conn, spec, cols)
                result["tables"][spec["table"]] = {"spec": spec, "present": True, "columns": meta, "rows": rows}
            await tr.rollback()
        finally:
            await conn.close()
    return result


def fingerprint(meta: list[dict[str, Any]]) -> str:
    return sha256_bytes(canon([[c["name"], c["pg_type"], c["nullable"], c["generated"]] for c in meta]).encode())


def build_archive(src: dict[str, Any], out_root: Path, *, extra: dict[str, Any] | None = None) -> Path:
    created = now_utc()
    tables_meta: list[dict[str, Any]] = []
    encoded: dict[str, list[list[Any]]] = {}
    for spec in TABLES:
        t = src["tables"].get(spec["table"])
        if t is None:
            continue
        cols = [c["name"] for c in t["columns"]]
        kinds = [kind_of(c["pg_type"]) for c in t["columns"]]
        rows = [[encode_value(k, v) for k, v in zip(kinds, r)] for r in t["rows"]]
        encoded[spec["table"]] = rows
        tables_meta.append({"table": spec["table"], "db": spec["db"], "present_in_source": t["present"], "pk": spec["pk"],
                            "predicate": spec["where"] or "(every row)", "sensitivity": spec["sens"], "description": spec["note"],
                            "columns": [{"name": c["name"], "pg_type": c["pg_type"], "nullable": c["nullable"], "generated": c["generated"],
                                         "kind": k, "description": FIELD_NOTES.get((spec["table"], c["name"]), "")}
                                        for c, k in zip(t["columns"], kinds)],
                            "source_rows": len(t["rows"]), "schema_fingerprint": fingerprint(t["columns"]) if t["present"] else None})
    basis = sha256_bytes(canon([[m["table"], m["schema_fingerprint"]] for m in tables_meta]).encode() + created.isoformat().encode()
                         + os.urandom(8))
    archive_id = f"DA-{created.strftime('%Y%m%dT%H%M%SZ')}-{basis[:8]}"
    out_root.mkdir(parents=True, exist_ok=True, mode=0o700)
    adir = out_root / archive_id
    adir.mkdir(mode=0o700)  # refuses to reuse an id
    old = os.umask(0o077)
    try:
        header = {"format": FORMAT, "version": FORMAT_VERSION, "archive_id": archive_id, "created_utc": created.isoformat(),
                  "value_encoding": "PostgreSQL text output in UTC/ISO (strings); integers and booleans native; json/jsonb parsed "
                                    "(or {\"$json_text\": exact text}); NULL = null. numeric and timestamps are strings, never floats.",
                  "tables": [{"index": i, "table": m["table"], "db": m["db"], "pk": m["pk"], "rows": m["source_rows"],
                              "columns": [c["name"] for c in m["columns"]], "kinds": [c["kind"] for c in m["columns"]]}
                             for i, m in enumerate(tables_meta)]}
        mapping: list[list[Any]] = []
        data_buf = io.BytesIO()
        line_no = 0
        with gzip.GzipFile(fileobj=data_buf, mode="wb", compresslevel=9, mtime=0) as gz:
            def put(obj: Any) -> None:
                nonlocal line_no
                gz.write(json.dumps(obj, separators=(",", ":"), ensure_ascii=False).encode("utf-8") + b"\n")
                line_no += 1
            put(header)
            per_table_digest: dict[str, str] = {}
            raw_bytes = 0
            for i, m in enumerate(tables_meta):
                spec = spec_of(m["table"])
                cols = [c["name"] for c in m["columns"]]
                digs = []
                for r in encoded[m["table"]]:
                    put([i, *r])
                    d = row_digest(r)
                    digs.append(d)
                    mapping.append([m["table"], pk_text(spec, cols, r), line_no, d[:MAP_DIGEST_CHARS]])
                    raw_bytes += len(canon(r))
                per_table_digest[m["table"]] = digest_of(digs)
        (adir / DATA_FILE).write_bytes(data_buf.getvalue())
        map_buf = io.BytesIO()
        with gzip.GzipFile(fileobj=map_buf, mode="wb", compresslevel=9, mtime=0) as gz:
            for m_ in mapping:
                gz.write(json.dumps(m_, separators=(",", ":")).encode() + b"\n")
        (adir / MAP_FILE).write_bytes(map_buf.getvalue())
        dictionary = {"archive_id": archive_id, "tables": tables_meta}
        (adir / DICTIONARY_JSON).write_text(json.dumps(dictionary, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        (adir / DICTIONARY_MD).write_text(render_dictionary(dictionary), encoding="utf-8")
        total_rows = sum(m["source_rows"] for m in tables_meta)
        manifest = {
            "format": FORMAT, "format_version": FORMAT_VERSION, "archive_id": archive_id, "created_utc": created.isoformat(),
            "tool": {"name": TOOL_NAME, "version": TOOL_VERSION, "python": sys.version.split()[0], "asyncpg": _asyncpg_version()},
            "sources": {db: info for db, info in src["databases"].items()},
            "tables": [{"table": m["table"], "db": m["db"], "predicate": m["predicate"], "present_in_source": m["present_in_source"],
                        "source_rows": m["source_rows"], "archived_rows": len(encoded[m["table"]]),
                        "rows_after_compaction": len(encoded[m["table"]]), "pk": m["pk"],
                        "row_digest_of_digests": per_table_digest[m["table"]], "schema_fingerprint": m["schema_fingerprint"],
                        "sensitivity": m["sensitivity"]} for m in tables_meta],
            "totals": {"source_rows": total_rows, "archived_rows": sum(len(v) for v in encoded.values()),
                       "uncompressed_row_bytes": raw_bytes, "archive_data_bytes": (adir / DATA_FILE).stat().st_size,
                       "map_bytes": (adir / MAP_FILE).stat().st_size},
            "transformations": [
                "No record, column or value was omitted, rounded, converted or re-timezoned.",
                "Every column was read as PostgreSQL text output under TimeZone=UTC, DateStyle=ISO, extra_float_digits=3 and then coded by type: "
                "integers/booleans native, json/jsonb parsed (exact text kept when re-serialisation would differ), everything else the exact text string.",
                "Compaction = column names stored once per table (rows are positional arrays) + gzip level 9. No row was merged or de-duplicated; "
                "rows are never dropped as duplicates (a duplicate primary key is an error).",
                "Generated columns (support_donations.amount_minor) are archived as values and recomputed on restore."],
            "files": {}, "signature": None,
            "signing_note": "Unsigned: no approved signing key is configured for this tool. Sign manifest.json out-of-band "
                            "(e.g. `gpg --detach-sign --armor manifest.json`) with a key owned by the data-protection owner.",
        }
        if extra:
            manifest.update(extra)
        for name in (DATA_FILE, MAP_FILE, DICTIONARY_JSON, DICTIONARY_MD):
            manifest["files"][name] = {"sha256": sha256_file(adir / name), "bytes": (adir / name).stat().st_size}
        (adir / MANIFEST).write_text(json.dumps(manifest, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        sums = "".join(f"{sha256_file(adir / n)}  {n}\n" for n in (DATA_FILE, MAP_FILE, DICTIONARY_JSON, DICTIONARY_MD, MANIFEST))
        (adir / SUMS).write_text(sums, encoding="utf-8")
        for p in adir.iterdir():
            p.chmod(0o600)
    finally:
        os.umask(old)
    return adir


def _asyncpg_version() -> str | None:
    try:
        import asyncpg  # noqa: PLC0415
        return asyncpg.__version__
    except Exception:  # noqa: BLE001
        return None


def render_dictionary(d: dict[str, Any]) -> str:
    lines = [f"# Donation archive data dictionary — {d['archive_id']}", "",
             "Self-describing: this archive needs no donation tables or donation application code to be read.",
             "File `donation_archive.jsonl.gz` is gzip'd JSON Lines. Line 1 is a header listing every table (index, columns, kinds).",
             "Every later line is `[table_index, v1, v2, ...]` with values in the header's column order. Values: integers and booleans "
             "native; `json`/`jsonb` columns parsed JSON (or `{\"$json_text\": \"...\"}` when exact text had to be kept); every other "
             "type is the exact PostgreSQL text (numeric as a decimal string, timestamptz as `YYYY-MM-DD HH:MM:SS[.ffffff]+00` in UTC, "
             "uuid as text); `null` = SQL NULL.", ""]
    for t in d["tables"]:
        lines += [f"## {t['table']}  ({t['db']} database)", "", f"{t['description']}. Rows archived: {t['source_rows']}. "
                  f"Selection: {t['predicate']}. Primary key: {', '.join(t['pk'])}. Sensitivity: {t['sensitivity']}.", "",
                  "| column | PostgreSQL type | nullable | encoding | meaning |", "|---|---|---|---|---|"]
        for c in t["columns"]:
            gen = " (generated)" if c["generated"] else ""
            lines.append(f"| {c['name']}{gen} | {c['pg_type']} | {'yes' if c['nullable'] else 'no'} | {c['kind']} | {c['description']} |")
        lines.append("")
    return "\n".join(lines) + "\n"


# ── reading an archive (no database) ──────────────────────────────────────────────────────────────────────────────
def load_archive(adir: Path) -> dict[str, Any]:
    """Parse the archive. Raises ArchiveError on any structural problem."""
    for n in (DATA_FILE, MAP_FILE, MANIFEST, SUMS, DICTIONARY_JSON):
        if not (adir / n).is_file():
            raise ArchiveError(f"archive file missing: {n}")
    manifest = json.loads((adir / MANIFEST).read_text(encoding="utf-8"))
    try:
        with gzip.open(adir / DATA_FILE, "rb") as gz:
            lines = [json.loads(line) for line in gz.read().decode("utf-8").splitlines()]
    except (OSError, EOFError, ValueError, UnicodeDecodeError) as e:
        raise ArchiveError(f"archive data unreadable: {e}") from e
    if not lines or lines[0].get("format") != FORMAT:
        raise ArchiveError("archive header missing or wrong format")
    header = lines[0]
    tables: dict[str, dict[str, Any]] = {t["table"]: {"index": t["index"], "meta": t, "rows": []} for t in header["tables"]}
    by_index = {t["index"]: t["table"] for t in header["tables"]}
    for ln, row in enumerate(lines[1:], start=2):
        if not isinstance(row, list) or not row or row[0] not in by_index:
            raise ArchiveError(f"line {ln}: malformed row")
        tname = by_index[row[0]]
        if len(row) - 1 != len(tables[tname]["meta"]["columns"]):
            raise ArchiveError(f"line {ln}: {tname} row has {len(row) - 1} values, expected {len(tables[tname]['meta']['columns'])}")
        tables[tname]["rows"].append((ln, row[1:]))
    try:
        with gzip.open(adir / MAP_FILE, "rb") as gz:
            mapping = [json.loads(line) for line in gz.read().decode("utf-8").splitlines()]
    except (OSError, EOFError, ValueError) as e:
        raise ArchiveError(f"mapping file unreadable: {e}") from e
    return {"manifest": manifest, "header": header, "tables": tables, "mapping": mapping}


def verify_archive_files(adir: Path, *, registry_root: Path | None = None) -> dict[str, Any]:
    """Archive-internal integrity. Every problem is collected; the caller decides (remove: any problem aborts)."""
    problems: list[str] = []
    checks: dict[str, Any] = {}
    try:
        a = load_archive(adir)
    except ArchiveError as e:
        return {"ok": False, "problems": [str(e)], "checks": checks}
    man, header = a["manifest"], a["header"]
    aid = man.get("archive_id")
    if not ARCHIVE_ID_RE.match(str(aid)):
        problems.append("manifest archive_id is malformed")
    if header.get("archive_id") != aid:
        problems.append("archive_id differs between header and manifest")
    if adir.name != aid:
        problems.append(f"archive directory name {adir.name!r} differs from archive_id")
    # checksums
    sums = {}
    for line in (adir / SUMS).read_text(encoding="utf-8").splitlines():
        if line.strip():
            digest, _, name = line.partition("  ")
            sums[name] = digest
    for name in (DATA_FILE, MAP_FILE, DICTIONARY_JSON, DICTIONARY_MD, MANIFEST):
        if name not in sums:
            problems.append(f"SHA256SUMS has no entry for {name}")
        elif not (adir / name).is_file():
            problems.append(f"missing file {name}")
        elif sha256_file(adir / name) != sums[name]:
            problems.append(f"checksum mismatch: {name}")
    for name, info in man.get("files", {}).items():
        if (adir / name).is_file() and sha256_file(adir / name) != info["sha256"]:
            problems.append(f"manifest checksum mismatch: {name}")
    checks["checksums"] = "checked"
    # counts per table
    for mt in man["tables"]:
        t = a["tables"].get(mt["table"])
        n = len(t["rows"]) if t else 0
        if mt["archived_rows"] != n:
            problems.append(f"{mt['table']}: manifest says {mt['archived_rows']} archived rows, file holds {n}")
        if mt["source_rows"] != mt["archived_rows"]:
            problems.append(f"{mt['table']}: source_rows {mt['source_rows']} != archived_rows {mt['archived_rows']}")
        if t:
            cols = t["meta"]["columns"]
            seen: set[str] = set()
            digs = []
            for _, r in t["rows"]:
                k = pk_text(spec_of(mt["table"]), cols, r)
                if k in seen:
                    problems.append(f"{mt['table']}: duplicate primary key in archive")
                    break
                seen.add(k)
                digs.append(row_digest(r))
            if digest_of(digs) != mt["row_digest_of_digests"]:
                problems.append(f"{mt['table']}: row digest does not match manifest")
    if man["totals"]["archived_rows"] != sum(len(t["rows"]) for t in a["tables"].values()):
        problems.append("manifest total archived_rows does not match the data file")
    # mapping covers every row exactly once
    mapped = {(m[0], m[1]): m for m in a["mapping"]}
    if len(mapped) != len(a["mapping"]):
        problems.append("mapping file has duplicate entries")
    for tname, t in a["tables"].items():
        cols = t["meta"]["columns"]
        for ln, r in t["rows"]:
            m = mapped.get((tname, pk_text(spec_of(tname), cols, r)))
            if m is None:
                problems.append(f"{tname}: row at line {ln} missing from source_to_archive_map")
            elif m[2] != ln or m[3] != row_digest(r)[:MAP_DIGEST_CHARS]:
                problems.append(f"{tname}: mapping disagrees with the data at line {ln}")
    if len(a["mapping"]) != sum(len(t["rows"]) for t in a["tables"].values()):
        problems.append("mapping file entry count differs from the number of archived rows")
    # relationships
    rel_problems, rel_unresolved = relationship_problems(a)
    problems += rel_problems
    checks["relationships"] = {"unresolved_cross_database_refs": rel_unresolved}
    # receipts: every archived donation carries a receipt reference
    don = a["tables"].get("support_donations")
    if don:
        cols = don["meta"]["columns"]
        ri = cols.index("receipt") if "receipt" in cols else -1
        missing = sum(1 for _, r in don["rows"] if ri < 0 or not r[ri])
        if missing:
            problems.append(f"support_donations: {missing} donation(s) without a receipt reference")
    # duplicate archive ids across the archive store
    if registry_root is not None and registry_root.is_dir():
        for sib in registry_root.iterdir():
            mf = sib / MANIFEST
            if sib.is_dir() and sib.resolve() != adir.resolve() and mf.is_file():
                try:
                    if json.loads(mf.read_text(encoding="utf-8")).get("archive_id") == aid:
                        problems.append(f"duplicate archive id also used by {sib.name}")
                except ValueError:
                    pass
    return {"ok": not problems, "problems": problems, "checks": checks, "archive_id": aid}


def relationship_problems(a: dict[str, Any]) -> tuple[list[str], dict[str, int]]:
    problems: list[str] = []
    ids: dict[str, set[str]] = {}
    for tname, t in a["tables"].items():
        cols = t["meta"]["columns"]
        if not cols:
            ids[tname] = set()
            continue
        ids[tname] = {str(r[cols.index(spec_of(tname)["pk"][0])]) for _, r in t["rows"]}
    for child, ccol, parent, pcol, nullable in RELATIONS:
        c = a["tables"].get(child)
        p = a["tables"].get(parent)
        if not c or not c["rows"]:
            continue
        cols = c["meta"]["columns"]
        if ccol not in cols:
            problems.append(f"{child}: column {ccol} missing")
            continue
        ci = cols.index(ccol)
        pids = ids.get(parent, set()) if p else set()
        bad = 0
        for _, r in c["rows"]:
            v = r[ci]
            if v is None:
                if not nullable:
                    bad += 1
            elif str(v) not in pids:
                bad += 1
        if bad:
            problems.append(f"{child}.{ccol} -> {parent}.{pcol}: {bad} row(s) with a missing transaction relationship")
    unresolved = {}
    tok = a["tables"].get("billing_handover_tokens")
    if tok:
        cols = tok["meta"]["columns"]
        if "donation_id" in cols:
            di = cols.index("donation_id")
            pids = ids.get("support_donations", set())
            unresolved["billing_handover_tokens.donation_id -> support_donations.id (different database)"] = sum(
                1 for _, r in tok["rows"] if r[di] is not None and str(r[di]) not in pids)
    return problems, unresolved


# ── independent comparison with the source (different SQL path: to_jsonb, typed comparators) ───────────────────────
TS_RE = re.compile(r"^(\d{4}-\d{2}-\d{2})[ T](\d{2}:\d{2}:\d{2})(\.\d+)?(Z|[+-]\d{2}(?::?\d{2})?)?$")


def norm_ts(s: str) -> str:
    m = TS_RE.match(s)
    if not m:
        return s
    date, clock, frac, tz = m.groups()
    frac = (frac or ".").ljust(7, "0")[:7].rstrip(".")
    if tz is None or tz == "Z":
        tz = "+00:00"
    elif re.fullmatch(r"[+-]\d{2}", tz):
        tz += ":00"
    elif re.fullmatch(r"[+-]\d{4}", tz):
        tz = tz[:3] + ":" + tz[3:]
    return f"{date}T{clock}{frac}{tz}"


def same_value(pg_type: str, archived: Any, source_json: Any) -> bool:
    """archived = value in the archive; source_json = value from to_jsonb(row) (parsed with Decimal floats)."""
    if archived is None or source_json is None:
        return archived is None and source_json is None
    k = kind_of(pg_type)
    if k == "int":
        return isinstance(source_json, int) and not isinstance(source_json, bool) and int(archived) == source_json
    if k == "bool":
        return archived is source_json
    if k == "json":
        if isinstance(archived, dict) and set(archived) == {"$json_text"}:
            archived = json.loads(archived["$json_text"], parse_float=Decimal, parse_int=int)
        return normalise_json(archived) == normalise_json(source_json)
    if pg_type == "numeric":
        return isinstance(source_json, (Decimal, int)) and str(Decimal(str(archived))) == str(Decimal(source_json))
    if pg_type.startswith("timestamp"):
        return norm_ts(str(archived)) == norm_ts(str(source_json))
    return str(archived) == str(source_json)


def normalise_json(v: Any) -> str:
    """Canonical text of a JSON value where every number is compared numerically (1.0 == 1.00), keys sorted."""
    def conv(x: Any) -> Any:
        if isinstance(x, bool) or x is None or isinstance(x, str):
            return x
        if isinstance(x, (int, float, Decimal)):
            d = Decimal(repr(x)) if isinstance(x, float) else Decimal(x)
            return {"$n": format(d.normalize(), "f")}
        if isinstance(x, list):
            return [conv(i) for i in x]
        if isinstance(x, dict):
            return {k: conv(i) for k, i in x.items()}
        return str(x)
    return canon(conv(v))


async def compare_with_source(adir: Path, dsns: dict[str, str], *, conns: dict[str, Any] | None = None) -> dict[str, Any]:
    """Row-for-row comparison of the archive with the live source. Pass `conns` to reuse open transactions (remove)."""
    a = load_archive(adir)
    problems: list[str] = []
    per_table: dict[str, Any] = {}
    own: dict[str, Any] = {}
    trs: dict[str, Any] = {}
    try:
        for db, dsn in dsns.items():
            if conns and db in conns:
                continue
            c = await connect(dsn, bypass_rls=True)
            own[db] = c
            trs[db] = await begin_ro(c)
        use = {**own, **(conns or {})}
        for spec in TABLES:
            if spec["db"] not in use:
                continue
            tname = spec["table"]
            conn = use[spec["db"]]
            at = a["tables"].get(tname)
            archived_rows = at["rows"] if at else []
            exists = await table_exists(conn, tname)
            if not exists:
                if archived_rows:
                    per_table[tname] = {"source_rows": 0, "archive_rows": len(archived_rows), "table_absent": True}
                else:
                    per_table[tname] = {"source_rows": 0, "archive_rows": 0, "table_absent": True}
                continue
            meta = await column_meta(conn, tname)
            acols = at["meta"]["columns"] if at else []
            types = {c["name"]: c["pg_type"] for c in meta}
            if at and [c["name"] for c in meta] != acols:
                problems.append(f"{tname}: source columns {[c['name'] for c in meta]} differ from the archived columns")
                continue
            sel = f"SELECT to_jsonb(t) AS j FROM {table_sql(spec)} t{where_sql(spec)}"
            src = {}
            for r in await conn.fetch(sel):
                j = json.loads(r["j"], parse_float=Decimal, parse_int=int)
                src[pk_text(spec, [c["name"] for c in meta], [j[c["name"]] for c in meta])] = j
            arch = {}
            for ln, r in archived_rows:
                arch[pk_text(spec, acols, r)] = (ln, r)
            missing_in_archive = sorted(set(src) - set(arch))
            extra_in_archive = sorted(set(arch) - set(src))
            mism = 0
            for k in set(src) & set(arch):
                ln, r = arch[k]
                for c, v in zip(acols, r):
                    if not same_value(types[c], v, src[k].get(c)):
                        mism += 1
                        break
            per_table[tname] = {"source_rows": len(src), "archive_rows": len(arch), "missing_in_archive": len(missing_in_archive),
                                "extra_in_archive": len(extra_in_archive), "value_mismatches": mism}
            if missing_in_archive:
                problems.append(f"{tname}: {len(missing_in_archive)} source record(s) are not in the archive")
            if extra_in_archive:
                problems.append(f"{tname}: {len(extra_in_archive)} archived record(s) not found in the source")
            if mism:
                problems.append(f"{tname}: {mism} record(s) differ in value between source and archive")
    finally:
        for db, tr in trs.items():
            await tr.rollback()
        for c in own.values():
            await c.close()
    return {"ok": not problems, "problems": problems, "per_table": per_table}


# ── isolated read-back ────────────────────────────────────────────────────────────────────────────────────────────
def readback(adir: Path) -> dict[str, Any]:
    """Reconstruct every archived record into an in-memory SQLite database, enforce the relationships there and re-derive
    the digests from what was reconstructed. Needs nothing but the archive."""
    a = load_archive(adir)
    problems: list[str] = []
    db = sqlite3.connect(":memory:")
    db.execute("PRAGMA foreign_keys = ON")
    order = ["support_donations", "support_donation_transitions", "support_donation_refunds", "support_donation_disputes",
             "support_donation_provider_events", "support_donation_webhook_events", "billing_events", "billing_handover_tokens"]
    for tname in order:
        t = a["tables"].get(tname)
        if not t or not t["meta"]["columns"]:
            continue
        cols = t["meta"]["columns"]
        pk = spec_of(tname)["pk"]
        fk = "".join(f", FOREIGN KEY ({qi(c)}) REFERENCES {qi(p)}({qi(pc)})" for ch, c, p, pc, _ in RELATIONS if ch == tname)
        db.execute(f"CREATE TABLE {qi(tname)} ({', '.join(qi(c) for c in cols)}, PRIMARY KEY ({', '.join(qi(c) for c in pk)}){fk})")
        kinds = t["meta"]["kinds"]
        for _, r in t["rows"]:
            vals = [json.dumps(v, separators=(",", ":")) if kinds[i] == "json" and v is not None else v for i, v in enumerate(r)]
            db.execute(f"INSERT INTO {qi(tname)} VALUES ({', '.join('?' * len(cols))})", vals)
    bad = db.execute("PRAGMA foreign_key_check").fetchall()
    if bad:
        problems.append(f"read-back: {len(bad)} foreign-key violation(s) among reconstructed records")
    counts = {}
    for tname in order:
        t = a["tables"].get(tname)
        if not t or not t["meta"]["columns"]:
            continue
        n = db.execute(f"SELECT count(*) FROM {qi(tname)}").fetchone()[0]
        counts[tname] = n
        if n != len(t["rows"]):
            problems.append(f"read-back: {tname} reconstructed {n} rows, archive holds {len(t['rows'])}")
        mt = next(m for m in a["manifest"]["tables"] if m["table"] == tname)
        if n != mt["source_rows"]:
            problems.append(f"read-back: {tname} reconstructed {n} rows, source had {mt['source_rows']}")
        cols = t["meta"]["columns"]
        kinds = t["meta"]["kinds"]
        digs = []
        # Rebuild every row from what SQLite reconstructed (JSON cells re-parsed) and digest it exactly as the exporter did.
        for r in db.execute(f"SELECT * FROM {qi(tname)}"):
            vals = [json.loads(v) if kinds[i] == "json" and v is not None else v for i, v in enumerate(r)]
            digs.append(row_digest(vals))
        if digest_of(digs) != mt["row_digest_of_digests"]:
            problems.append(f"read-back: {tname} digest mismatch")
    db.close()
    return {"ok": not problems, "problems": problems, "reconstructed_rows": counts}


# ── removal (the only destructive code) ───────────────────────────────────────────────────────────────────────────
async def digest_unrelated(conn, db: str) -> dict[str, tuple[int, str]]:
    """Order-independent digest of every row that is NOT a donation record. Includes the shared tables (minus the
    donation predicate) so 'subscription and tenant data unchanged' is proven by a before/after comparison."""
    tables = [r["tablename"] for r in await conn.fetch("SELECT tablename FROM pg_tables WHERE schemaname = 'public' ORDER BY 1")]
    excluded = BILLING_TABLES_EXCLUDED_FROM_DIGEST if db == "billing" else AUTH_TABLES_EXCLUDED_FROM_DIGEST
    out: dict[str, tuple[int, str]] = {}
    for t in tables:
        if t in excluded:
            continue
        spec = next((s for s in TABLES if s["table"] == t and s["db"] == db), None)
        where = f"WHERE NOT ({spec['where']})" if spec and spec["where"] else ""
        if t == "billing_handover_tokens":
            expr = "t.jti, t.org_id, t.admin_id, t.purpose, t.created_at"  # donation_id is the column the migration drops
            row = f"row({expr})::text"
        else:
            row = "t::text"
        r = await conn.fetchrow(f"SELECT count(*) AS n, coalesce(md5(string_agg(md5({row}), '' ORDER BY md5({row}))), '') AS d "
                                f"FROM public.{qi(t)} t {where}")
        out[t] = (r["n"], r["d"])
    return out


async def subscription_cross_refs(conn) -> dict[str, int]:
    """Subscription rows that point at an archived donation event (must be 0 — they would be orphaned by the removal)."""
    out: dict[str, int] = {}
    if await table_exists(conn, "subscription_payments"):
        out["subscription_payments.event_id -> donation event"] = await conn.fetchval(
            "SELECT count(*) FROM subscription_payments p JOIN billing_events e ON e.event_id = p.event_id WHERE e.event_type LIKE 'donation.%'")
        out["subscription_payments.event_type like donation.%"] = await conn.fetchval(
            "SELECT count(*) FROM subscription_payments WHERE event_type LIKE 'donation.%'")
    if await table_exists(conn, "subscription_transitions"):
        out["subscription_transitions.event_id -> donation event"] = await conn.fetchval(
            "SELECT count(*) FROM subscription_transitions p JOIN billing_events e ON e.event_id = p.event_id WHERE e.event_type LIKE 'donation.%'")
    if await table_exists(conn, "billing_events"):
        out["donation events that carry an aeiv_subscription_id"] = await conn.fetchval(
            "SELECT count(*) FROM billing_events WHERE event_type LIKE 'donation.%' AND aeiv_subscription_id IS NOT NULL")
    return out


async def remove(adir: Path, dsns: dict[str, str], *, execute: bool, confirm_id: str | None, expect_db: dict[str, str],
                 registry_root: Path | None, report: dict[str, Any]) -> None:
    """Verify -> lock -> re-verify inside the transaction -> delete exactly the archived rows -> migrate -> post-check -> commit."""
    files = verify_archive_files(adir, registry_root=registry_root)
    report["archive_file_checks"] = files
    if not files["ok"]:
        raise ArchiveError("archive failed integrity checks: " + "; ".join(files["problems"]))
    rb = readback(adir)
    report["readback"] = rb
    if not rb["ok"]:
        raise ArchiveError("archive read-back failed: " + "; ".join(rb["problems"]))
    a = load_archive(adir)
    aid = a["manifest"]["archive_id"]
    if execute and confirm_id != aid:
        raise ArchiveError(f"--confirm-archive-id must equal the archive id ({aid}); refusing to delete")
    conns: dict[str, Any] = {}
    txs: dict[str, Any] = {}
    try:
        for db, dsn in dsns.items():
            c = await connect(dsn, bypass_rls=True)
            conns[db] = c
            name = await c.fetchval("SELECT current_database()")
            want = expect_db.get(db)
            if execute and want != name:
                raise ArchiveError(f"--expect-{db}-database {want!r} does not match the connected database {name!r}")
            await c.execute("SET default_transaction_read_only = off")
            tr = c.transaction(isolation="serializable")
            await tr.start()
            txs[db] = tr
            await c.execute("SELECT set_config('app.bypass_rls', 'on', true)")
            await c.execute("SET LOCAL lock_timeout = '15s'")
            for spec in [t for t in TABLES if t["db"] == db]:
                if await table_exists(c, spec["table"]):
                    await c.execute(f"LOCK TABLE {table_sql(spec)} IN SHARE ROW EXCLUSIVE MODE")
        # 1. the archive still equals the (now locked) source
        cmp = await compare_with_source(adir, dsns, conns=conns)
        report["source_comparison"] = cmp
        if not cmp["ok"]:
            raise ArchiveError("archive no longer matches the source: " + "; ".join(cmp["problems"]))
        # 2. nothing in subscription data points at donation rows; baseline digests of everything else
        before: dict[str, dict[str, tuple[int, str]]] = {}
        for db, c in conns.items():
            xr = await subscription_cross_refs(c) if db == "auth" else {}
            report.setdefault("cross_refs", {})[db] = xr
            if any(v for v in xr.values()):
                raise ArchiveError(f"subscription data references donation records: {xr}")
            before[db] = await digest_unrelated(c, db)
        # 3. exact-predicate deletion with count assertions (children first)
        deleted: dict[str, int] = {}
        for tname in ["support_donation_webhook_events", "support_donation_provider_events", "support_donation_disputes", "support_donation_refunds",
                      "support_donation_transitions", "support_donations", "billing_events", "billing_handover_tokens"]:
            spec = spec_of(tname)
            c = conns.get(spec["db"])
            if c is None or not await table_exists(c, tname):
                continue
            want_n = len(a["tables"][tname]["rows"]) if tname in a["tables"] else 0
            total_before = await c.fetchval(f"SELECT count(*) FROM {table_sql(spec)}")
            matching = await c.fetchval(f"SELECT count(*) FROM {table_sql(spec)}{where_sql(spec)}")
            if matching != want_n:
                raise ArchiveError(f"{tname}: predicate matches {matching} rows but the archive holds {want_n}")
            if spec["where"]:  # shared table: the predicate must be a strict subset
                kept = total_before - matching
                report.setdefault("shared_table_preview", {})[tname] = {"matching_donation_rows": matching, "other_rows_kept": kept}
            tag = await c.execute(f"DELETE FROM {table_sql(spec)}{where_sql(spec)}")
            n = int(tag.split()[-1])
            if n != want_n:
                raise ArchiveError(f"{tname}: deleted {n} rows, archive holds {want_n}")
            left = await c.fetchval(f"SELECT count(*) FROM {table_sql(spec)}{where_sql(spec)}")
            if left:
                raise ArchiveError(f"{tname}: {left} matching rows remain after deletion")
            if spec["where"] and await c.fetchval(f"SELECT count(*) FROM {table_sql(spec)}") != total_before - n:
                raise ArchiveError(f"{tname}: rows outside the donation predicate changed")
            deleted[tname] = n
        report["deleted_rows"] = deleted
        # 4. forward migration (refuses itself if a donation row survived) + ledger entry the runner will accept
        for db, c in conns.items():
            sql_path = MIGRATION_BILLING if db == "billing" else MIGRATION_AUTH
            sql = sql_path.read_text(encoding="utf-8")
            await c.execute("CREATE TABLE IF NOT EXISTS schema_migrations (filename text PRIMARY KEY, checksum text NOT NULL, "
                            "applied_at timestamptz NOT NULL DEFAULT now())")
            await c.execute(sql)
            await c.execute("INSERT INTO schema_migrations (filename, checksum) VALUES ($1, $2) ON CONFLICT (filename) "
                            "DO UPDATE SET checksum = EXCLUDED.checksum, applied_at = now()",
                            sql_path.name, sha256_bytes(sql.encode("utf-8")))
        # 5. unrelated data identical; donation objects gone
        for db, c in conns.items():
            after = await digest_unrelated(c, db)
            if after != before[db]:
                changed = sorted(k for k in set(after) | set(before[db]) if after.get(k) != before[db].get(k))
                raise ArchiveError(f"{db}: non-donation data changed during removal: {changed}")
            report.setdefault("unrelated_data_unchanged", {})[db] = {t: n for t, (n, _) in after.items()}
            left = await donation_objects(c)
            if left:
                raise ArchiveError(f"{db}: donation-specific schema objects remain: {left}")
        if not execute:
            report["mode"] = "dry-run: everything above was verified and then ROLLED BACK; nothing was changed"
            for tr in txs.values():
                await tr.rollback()
            txs.clear()
        else:
            for db, tr in list(txs.items()):
                await tr.commit()
                txs.pop(db)
            report["mode"] = "executed"
    except BaseException:
        for tr in txs.values():
            try:
                await tr.rollback()
            except Exception:  # noqa: BLE001
                pass
        raise
    finally:
        for c in conns.values():
            await c.close()


async def donation_objects(conn) -> list[str]:
    """Every donation-specific object still in the schema (tables, columns, indexes, constraints, views, functions, triggers, types, sequences)."""
    found: list[str] = []
    q = {
        "table": "SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relname ILIKE '%donat%' AND c.relkind IN ('r','p','v','m','S','i','f')",
        "column": "SELECT table_name||'.'||column_name FROM information_schema.columns WHERE table_schema='public' AND column_name ILIKE '%donat%'",
        "constraint": "SELECT conname FROM pg_constraint c JOIN pg_namespace n ON n.oid=c.connamespace WHERE n.nspname='public' AND (conname ILIKE '%donat%' OR pg_get_constraintdef(c.oid) ILIKE '%donat%')",
        "index": "SELECT indexname FROM pg_indexes WHERE schemaname='public' AND (indexname ILIKE '%donat%' OR indexdef ILIKE '%donat%')",
        "function": "SELECT p.proname FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname='public' AND p.prokind IN ('f','p') AND (p.proname ILIKE '%donat%' OR pg_get_functiondef(p.oid) ILIKE '%donat%')",
        "trigger": "SELECT tgname FROM pg_trigger WHERE NOT tgisinternal AND (tgname ILIKE '%donat%' OR pg_get_triggerdef(oid) ILIKE '%donat%')",
        "type": "SELECT t.typname FROM pg_type t JOIN pg_namespace n ON n.oid=t.typnamespace WHERE n.nspname='public' AND t.typname ILIKE '%donat%' AND t.typtype IN ('e','d','c') AND t.typrelid = 0",
        "view": "SELECT viewname FROM pg_views WHERE schemaname='public' AND (viewname ILIKE '%donat%' OR definition ILIKE '%donat%')",
    }
    for kind, sql in q.items():
        for r in await conn.fetch(sql):
            found.append(f"{kind}:{r[0]}")
    return found


# ── restore (rollback path) ───────────────────────────────────────────────────────────────────────────────────────
async def restore(adir: Path, dsns: dict[str, str], *, confirm_id: str | None, create_schema: bool, report: dict[str, Any]) -> None:
    files = verify_archive_files(adir)
    if not files["ok"]:
        raise ArchiveError("archive failed integrity checks: " + "; ".join(files["problems"]))
    a = load_archive(adir)
    aid = a["manifest"]["archive_id"]
    if confirm_id != aid:
        raise ArchiveError(f"--confirm-archive-id must equal the archive id ({aid})")
    inserted: dict[str, int] = {}
    for db, dsn in dsns.items():
        c = await connect(dsn, bypass_rls=True)
        try:
            await c.execute("SET default_transaction_read_only = off")
            async with c.transaction():
                await c.execute("SELECT set_config('app.bypass_rls', 'on', true)")
                if db == "billing" and create_schema:
                    for f in SCHEMA_FILES_BILLING:
                        await c.execute(f.read_text(encoding="utf-8"))
                    await c.execute("DELETE FROM schema_migrations WHERE filename = '0014_remove_donation_schema.sql'")
                if db == "auth" and create_schema:
                    await c.execute((REPO / "services/auth-svc/rollback/0043_remove_donation_schema_down.sql").read_text(encoding="utf-8"))
                for spec in [t for t in TABLES if t["db"] == db]:
                    t = a["tables"].get(spec["table"])
                    if not t or not t["rows"]:
                        continue
                    if not await table_exists(c, spec["table"]):
                        raise ArchiveError(f"{spec['table']} does not exist; run with --create-schema")
                    existing = await c.fetchval(f"SELECT count(*) FROM {table_sql(spec)}{where_sql(spec)}")
                    if existing:
                        raise ArchiveError(f"{spec['table']} already holds {existing} matching rows; restore needs an empty target")
                    live = {col["name"]: col for col in await column_meta(c, spec["table"])}
                    cols = t["meta"]["columns"]
                    use = [i for i, name in enumerate(cols) if (spec["table"], name) not in GENERATED and name in live]
                    missing = [name for name in cols if name not in live]
                    if missing:
                        raise ArchiveError(f"{spec['table']}: target lacks archived columns {missing}")
                    kinds = t["meta"]["kinds"]
                    ph = ", ".join(f"${n + 1}::text::{_cast(live[cols[i]])}" for n, i in enumerate(use))
                    sql = f"INSERT INTO {table_sql(spec)} ({', '.join(qi(cols[i]) for i in use)}) VALUES ({ph})"
                    # a bigserial restored with explicit ids must not collide later
                    for _, row in t["rows"]:
                        args = []
                        for i in use:
                            v = row[i]
                            if kinds[i] == "json":
                                if isinstance(v, dict) and set(v) == {"$json_text"}:
                                    v = v["$json_text"]  # exact original text
                                elif v is not None:
                                    v = json.dumps(v, ensure_ascii=False)
                            elif v is not None and kinds[i] in ("int", "bool"):
                                v = str(v).lower() if kinds[i] == "bool" else str(v)
                            args.append(v)
                        await c.execute(sql, *args)
                    for col in ("id",):
                        if col in cols and live[col]["pg_type"] == "bigint":
                            seq = await c.fetchval("SELECT pg_get_serial_sequence($1, $2)", f"public.{qi(spec['table'])}", col)
                            if seq:
                                await c.execute(f"SELECT setval($1, (SELECT coalesce(max({qi(col)}), 1) FROM {table_sql(spec)}))", seq)
                    inserted[spec["table"]] = len(t["rows"])
        finally:
            await c.close()
    cmp = await compare_with_source(adir, dsns)
    report["inserted_rows"] = inserted
    report["post_restore_comparison"] = cmp
    if not cmp["ok"]:
        raise ArchiveError("restored data does not match the archive: " + "; ".join(cmp["problems"]))


def _cast(col: dict[str, Any]) -> str:
    t = col["pg_type"]
    return {"timestamp with time zone": "timestamptz", "timestamp without time zone": "timestamp", "character varying": "text",
            "character": "text", "double precision": "float8", "USER-DEFINED": col["udt"]}.get(t, t)


# ── CLI ───────────────────────────────────────────────────────────────────────────────────────────────────────────
def dsn_map(args: argparse.Namespace) -> dict[str, str]:
    out = {}
    for db in ("billing", "auth"):
        v = getattr(args, f"{db}_dsn", None) or os.environ.get(f"DONATION_ARCHIVE_{db.upper()}_DSN")
        if v:
            out[db] = v
    return out


def say(obj: Any) -> None:
    print(json.dumps(obj, indent=1, default=str, ensure_ascii=False))


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    def common(sp: argparse.ArgumentParser, *, need_archive: bool = False, dsn: bool = True) -> None:
        if dsn:
            sp.add_argument("--billing-dsn", help="billing database DSN (or env DONATION_ARCHIVE_BILLING_DSN)")
            sp.add_argument("--auth-dsn", help="auth database DSN (or env DONATION_ARCHIVE_AUTH_DSN)")
        if need_archive:
            sp.add_argument("--archive", required=True, type=Path, help="archive directory")
            sp.add_argument("--registry-dir", type=Path, help="directory holding sibling archives (duplicate-id check)")

    s = sub.add_parser("inventory"); common(s)
    s = sub.add_parser("export"); common(s); s.add_argument("--out", required=True, type=Path)
    s = sub.add_parser("verify"); common(s, need_archive=True)
    s = sub.add_parser("readback"); common(s, need_archive=True, dsn=False)
    s = sub.add_parser("remove"); common(s, need_archive=True)
    s.add_argument("--execute", action="store_true", help="really delete (default: dry-run, rolled back)")
    s.add_argument("--confirm-archive-id")
    s.add_argument("--expect-billing-database"); s.add_argument("--expect-auth-database")
    s = sub.add_parser("restore"); common(s, need_archive=True)
    s.add_argument("--confirm-archive-id", required=True); s.add_argument("--create-schema", action="store_true")
    args = p.parse_args(argv)
    dsns = dsn_map(args) if hasattr(args, "billing_dsn") else {}
    report: dict[str, Any] = {"command": args.cmd, "tool_version": TOOL_VERSION}
    try:
        if args.cmd == "inventory":
            if not dsns:
                raise ArchiveError("give --billing-dsn and/or --auth-dsn")
            say(asyncio.run(inventory(dsns)))
        elif args.cmd == "export":
            if set(dsns) != {"billing", "auth"}:
                raise ArchiveError("export needs BOTH --billing-dsn and --auth-dsn so the archive is complete")
            src = asyncio.run(read_source(dsns))
            adir = build_archive(src, args.out)
            report.update(archive=str(adir), archive_id=adir.name, manifest=json.loads((adir / MANIFEST).read_text())["totals"])
            say(report)
        elif args.cmd == "verify":
            f = verify_archive_files(args.archive, registry_root=args.registry_dir)
            report["archive_file_checks"] = f
            if f["ok"]:
                report["readback"] = readback(args.archive)
                if dsns:
                    report["source_comparison"] = asyncio.run(compare_with_source(args.archive, dsns))
            ok = f["ok"] and report.get("readback", {}).get("ok", False) and report.get("source_comparison", {"ok": True})["ok"]
            report["ok"] = bool(ok)
            say(report)
            return 0 if ok else 1
        elif args.cmd == "readback":
            r = readback(args.archive)
            say(r)
            return 0 if r["ok"] else 1
        elif args.cmd == "remove":
            if set(dsns) != {"billing", "auth"}:
                raise ArchiveError("remove needs BOTH --billing-dsn and --auth-dsn")
            expect = {"billing": args.expect_billing_database, "auth": args.expect_auth_database}
            asyncio.run(remove(args.archive, dsns, execute=args.execute, confirm_id=args.confirm_archive_id, expect_db=expect,
                               registry_root=args.registry_dir, report=report))
            report["ok"] = True
            say(report)
        elif args.cmd == "restore":
            asyncio.run(restore(args.archive, dsns, confirm_id=args.confirm_archive_id, create_schema=args.create_schema, report=report))
            report["ok"] = True
            say(report)
    except ArchiveError as e:
        report.update(ok=False, error=str(e))
        say(report)
        return 2
    except Exception as e:  # noqa: BLE001 - database errors: class, SQLSTATE and message only (never the DETAIL, which can echo a failing row)
        report.update(ok=False, error=f"{type(e).__name__}: {str(e).splitlines()[0] if str(e) else ''}", sqlstate=getattr(e, "sqlstate", None))
        say(report)
        return 3
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
