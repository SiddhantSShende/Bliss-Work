"""Billing reads (credits, purchases, trials, currency).

Credits and money are deliberately separate:

* credit amounts are summed as credits — never mixed with a currency;
* monetary revenue is grouped by the purchase's ORIGINAL currency and is only
  totalled when that group has a single currency;
* the FX fields recorded on each purchase are returned verbatim when present.
  No conversion is recalculated here and no rate is invented.

If billingdb is missing, the routes return ``available: false`` before calling
this module at all.
"""
from __future__ import annotations

from typing import Any

from sqlalchemy import text
from sqlalchemy.ext.asyncio import AsyncConnection

from .common import DateRange, pct_change


def _ws(workspace_id: str | None, prefix: str = "") -> tuple[str, dict[str, Any]]:
    if workspace_id:
        col = "org_id" if not prefix else f"{prefix}.org_id"
        return f" AND {col} = :workspace", {"workspace": workspace_id}
    return "", {}


async def credit_summary(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> dict[str, object]:
    ws, params = _ws(workspace_id)
    base = {**params, "start": rng.start, "end": rng.end}
    purchased = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(credits), 0) FROM credit_purchases "
                "WHERE status = 'completed' AND completed_at >= :start AND completed_at < :end" + ws
            ),
            base,
        )
        or 0
    )
    prev_purchased = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(credits), 0) FROM credit_purchases "
                "WHERE status = 'completed' AND completed_at >= :prev_start AND completed_at < :prev_end" + ws
            ),
            {**params, "prev_start": rng.prev_start, "prev_end": rng.prev_end},
        )
        or 0
    )
    consumed = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(-delta), 0) FROM credit_ledger "
                "WHERE delta < 0 AND created_at >= :start AND created_at < :end" + ws
            ),
            base,
        )
        or 0
    )
    prev_consumed = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(-delta), 0) FROM credit_ledger "
                "WHERE delta < 0 AND created_at >= :prev_start AND created_at < :prev_end" + ws
            ),
            {**params, "prev_start": rng.prev_start, "prev_end": rng.prev_end},
        )
        or 0
    )
    granted_free = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(delta), 0) FROM credit_ledger "
                "WHERE delta > 0 AND reason <> 'credit_purchase' "
                "AND created_at >= :start AND created_at < :end" + ws
            ),
            base,
        )
        or 0
    )
    outstanding = int(
        await conn.scalar(
            text(
                "SELECT COALESCE(SUM(org_balance), 0) FROM ("
                "SELECT org_id, SUM(delta) AS org_balance FROM credit_ledger "
                "WHERE true" + ws + " GROUP BY org_id) ledger_balances"
            ),
            params,
        )
        or 0
    )
    # Credits are a usage unit, so they can be totalled per day regardless of
    # the currency each purchase was paid in. Monetary amounts are deliberately
    # NOT included here: summing amount_cents across currencies at this
    # granularity would silently mix INR/USD/EUR. Revenue by currency is
    # returned separately by revenue_summary().
    daily_purchased = (
        await conn.execute(
            text(
                "SELECT completed_at::date AS day, SUM(credits) AS credits "
                "FROM credit_purchases WHERE status = 'completed' "
                "AND completed_at >= :start AND completed_at < :end" + ws
                + " GROUP BY 1 ORDER BY 1"
            ),
            base,
        )
    ).mappings().all()
    daily_consumed = (
        await conn.execute(
            text(
                "SELECT created_at::date AS day, SUM(-delta) AS credits FROM credit_ledger "
                "WHERE delta < 0 AND created_at >= :start AND created_at < :end" + ws
                + " GROUP BY 1 ORDER BY 1"
            ),
            base,
        )
    ).mappings().all()
    by_workspace = (
        await conn.execute(
            text(
                "SELECT org_id, SUM(CASE WHEN delta > 0 THEN delta ELSE 0 END) AS granted, "
                "SUM(CASE WHEN delta < 0 THEN -delta ELSE 0 END) AS consumed, "
                "(array_agg(balance_after ORDER BY created_at DESC))[1] AS balance_after "
                "FROM credit_ledger "
                "WHERE created_at >= :start AND created_at < :end" + ws
                + " GROUP BY org_id ORDER BY consumed DESC LIMIT 50"
            ),
            base,
        )
    ).mappings().all()
    by_reference = (
        await conn.execute(
            text(
                "SELECT COALESCE(reference_type, 'unattributed') AS reference_type, "
                "COALESCE(reference_id, '') AS reference_id, SUM(-delta) AS consumed "
                "FROM credit_ledger WHERE delta < 0 AND created_at >= :start AND created_at < :end" + ws
                + " GROUP BY 1, 2 ORDER BY consumed DESC LIMIT 50"
            ),
            base,
        )
    ).mappings().all()

    return {
        "purchasedCredits": purchased,
        "prevPurchasedCredits": prev_purchased,
        "consumedCredits": consumed,
        "prevConsumedCredits": prev_consumed,
        "grantedFreeCredits": granted_free,
        "outstandingCredits": outstanding,
        "purchaseChangePct": pct_change(purchased, prev_purchased),
        "consumptionChangePct": pct_change(consumed, prev_consumed),
        "dailyPurchased": [
            {
                "date": row["day"].isoformat(),
                "credits": int(row["credits"] or 0),
            }
            for row in daily_purchased
        ],
        "dailyConsumed": [
            {"date": row["day"].isoformat(), "credits": int(row["credits"] or 0)}
            for row in daily_consumed
        ],
        "byWorkspace": [
            {
                "workspaceId": str(row["org_id"]),
                "granted": int(row["granted"] or 0),
                "consumed": int(row["consumed"] or 0),
                "balanceAfter": int(row["balance_after"] or 0),
            }
            for row in by_workspace
        ],
        "byReference": [
            {
                "referenceType": row["reference_type"],
                "referenceId": row["reference_id"],
                "consumed": int(row["consumed"] or 0),
            }
            for row in by_reference
        ],
    }


async def revenue_summary(
    conn: AsyncConnection,
    rng: DateRange,
    *,
    workspace_id: str | None,
    currency: str | None,
) -> dict[str, object]:
    ws, params = _ws(workspace_id)
    cur = " AND currency = :currency" if currency else ""
    if currency:
        params["currency"] = currency.lower()
    rows = (
        await conn.execute(
            text(
                "SELECT currency, count(*) AS purchases, COALESCE(SUM(amount_cents), 0) AS amount_cents, "
                "COALESCE(AVG(amount_cents), 0) AS avg_cents, "
                "COALESCE(SUM(credits), 0) AS credits "
                "FROM credit_purchases WHERE status = 'completed' "
                "AND completed_at >= :start AND completed_at < :end" + ws + cur
                + " GROUP BY currency ORDER BY amount_cents DESC"
            ),
            {**params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    all_currencies = [
        {
            "currency": str(row["currency"]).upper(),
            "purchases": int(row["purchases"] or 0),
            "amountCents": int(row["amount_cents"] or 0),
            "averageAmountCents": round(float(row["avg_cents"] or 0)),
            "credits": int(row["credits"] or 0),
        }
        for row in rows
    ]
    previous_rows = (
        await conn.execute(
            text(
                "SELECT currency, COALESCE(SUM(amount_cents), 0) AS amount_cents "
                "FROM credit_purchases WHERE status = 'completed' "
                "AND completed_at >= :prev_start AND completed_at < :prev_end" + ws + cur
                + " GROUP BY currency"
            ),
            {**params, "prev_start": rng.prev_start, "prev_end": rng.prev_end},
        )
    ).mappings().all()
    previous_by_currency = {
        str(row["currency"]).upper(): int(row["amount_cents"] or 0) for row in previous_rows
    }

    status_rows = (
        await conn.execute(
            text(
                "SELECT status, count(*) AS count FROM credit_purchases "
                "WHERE created_at >= :start AND created_at < :end" + ws + cur
                + " GROUP BY status"
            ),
            {**params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    providers = (
        await conn.execute(
            text(
                "SELECT COALESCE(payment_provider, 'unknown') AS provider, count(*) AS count, "
                "COALESCE(SUM(amount_cents), 0) AS amount_cents FROM credit_purchases "
                "WHERE status = 'completed' AND completed_at >= :start AND completed_at < :end"
                + ws + cur
                + " GROUP BY 1 ORDER BY amount_cents DESC"
            ),
            {**params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()
    fx_rows = (
        await conn.execute(
            text(
                "SELECT currency, fx_rate_used, fx_rate_source, fx_quoted_at, "
                "base_inr_cents, total_payable_inr_cents, count(*) AS count "
                "FROM credit_purchases WHERE fx_rate_used IS NOT NULL "
                "AND completed_at >= :start AND completed_at < :end" + ws + cur
                + " GROUP BY 1, 2, 3, 4, 5, 6 ORDER BY fx_quoted_at DESC NULLS LAST LIMIT 50"
            ),
            {**params, "start": rng.start, "end": rng.end},
        )
    ).mappings().all()

    # The one rule this endpoint must never break: only add money together
    # when every row is in the same recorded currency.
    can_total = len(all_currencies) <= 1
    # No rows is a measured zero, not an unavailable value. totalCurrency stays
    # null because no currency was observed in that range.
    total_cents = all_currencies[0]["amountCents"] if all_currencies else 0
    return {
        "byCurrency": all_currencies,
        "canTotal": can_total,
        "totalAmountCents": total_cents,
        "totalCurrency": all_currencies[0]["currency"] if all_currencies else None,
        "previousByCurrency": previous_by_currency,
        "reasonIfNotTotalled": (
            None
            if can_total
            else "Purchases span multiple currencies; they are shown per currency and never summed "
            "without an explicitly recorded FX rate and timestamp."
        ),
        "statusCounts": {row["status"]: int(row["count"] or 0) for row in status_rows},
        "providers": [
            {
                "provider": row["provider"],
                "purchases": int(row["count"] or 0),
                "amountCents": int(row["amount_cents"] or 0),
            }
            for row in providers
        ],
        "fxRecords": [
            {
                "currency": str(row["currency"]).upper(),
                "rate": float(row["fx_rate_used"]) if row["fx_rate_used"] is not None else None,
                "source": row["fx_rate_source"],
                "quotedAt": row["fx_quoted_at"].isoformat() if row["fx_quoted_at"] else None,
                "baseInrCents": int(row["base_inr_cents"]) if row["base_inr_cents"] is not None else None,
                "totalPayableInrCents": int(row["total_payable_inr_cents"])
                if row["total_payable_inr_cents"] is not None
                else None,
                "count": int(row["count"] or 0),
            }
            for row in fx_rows
        ],
        "available": True,
    }


async def ledger_entries(
    conn: AsyncConnection,
    rng: DateRange,
    *,
    workspace_id: str | None,
    page: int,
    page_size: int,
) -> tuple[list[dict[str, object]], int]:
    ws, params = _ws(workspace_id)
    where = " WHERE created_at >= :start AND created_at < :end" + ws
    qparams = {**params, "start": rng.start, "end": rng.end}
    total = int(await conn.scalar(text("SELECT count(*) FROM credit_ledger" + where), qparams) or 0)
    rows = (
        await conn.execute(
            text(
                "SELECT id, org_id, delta, balance_after, reason, reference_type, reference_id, "
                "idempotency_key, created_at FROM credit_ledger" + where
                + " ORDER BY created_at DESC LIMIT :limit OFFSET :offset"
            ),
            {**qparams, "limit": page_size, "offset": (page - 1) * page_size},
        )
    ).mappings().all()
    return (
        [
            {
                "id": str(row["id"]),
                "workspaceId": str(row["org_id"]),
                "delta": int(row["delta"]),
                "balanceAfter": int(row["balance_after"]),
                "reason": row["reason"],
                "referenceType": row["reference_type"],
                "referenceId": row["reference_id"],
                "idempotencyKey": row["idempotency_key"],
                "createdAt": row["created_at"].isoformat(),
                # The current ledger schema has no per-row user, module or
                # monetary currency columns. These are not invented here; the
                # UI labels them "not recorded" instead of showing a guess.
                "userId": None,
                "currency": None,
                "amountCents": None,
            }
            for row in rows
        ],
        total,
    )


async def trial_summary(
    conn: AsyncConnection, rng: DateRange, *, workspace_id: str | None
) -> dict[str, object]:
    ws, params = _ws(workspace_id)
    row = (
        await conn.execute(
            text(
                "SELECT "
                "count(*) FILTER (WHERE cycle_status = 'trial' "
                "                   AND (trial_ends_at IS NULL OR trial_ends_at > now())) AS active_trials, "
                "count(*) FILTER (WHERE trial_started_at >= :start AND trial_started_at < :end) AS started, "
                "count(*) FILTER (WHERE trial_ends_at >= :start AND trial_ends_at < :end) AS ended, "
                "count(*) FILTER (WHERE cycle_status = 'trial' AND trial_ends_at IS NOT NULL "
                "                   AND trial_ends_at > now() AND trial_ends_at <= now() + interval '7 days') AS ending_soon "
                "FROM org_membership_billing WHERE trial_started_at IS NOT NULL" + ws
            ),
            {**params, "start": rng.start, "end": rng.end},
        )
    ).mappings().one()
    trials = (
        await conn.execute(
            text(
                "SELECT org_id, user_id, trial_started_at, trial_ends_at, cycle_status, "
                "monthly_credits, next_renewal_at FROM org_membership_billing "
                "WHERE trial_started_at IS NOT NULL" + ws
                + " ORDER BY trial_started_at DESC LIMIT 100"
            ),
            params,
        )
    ).mappings().all()
    return {
        "activeTrials": int(row["active_trials"] or 0),
        "startedTrials": int(row["started"] or 0),
        "endedTrials": int(row["ended"] or 0),
        "endingSoon": int(row["ending_soon"] or 0),
        "trials": [
            {
                "workspaceId": str(r["org_id"]),
                "userId": str(r["user_id"]),
                "startedAt": r["trial_started_at"].isoformat() if r["trial_started_at"] else None,
                "endsAt": r["trial_ends_at"].isoformat() if r["trial_ends_at"] else None,
                "status": r["cycle_status"],
                "monthlyCredits": int(r["monthly_credits"] or 0),
                "nextRenewalAt": r["next_renewal_at"].isoformat() if r["next_renewal_at"] else None,
            }
            for r in trials
        ],
        "conversionAvailable": False,
        "conversionReason": (
            "The billing schema records trial_started_at and the current cycle_status but not a "
            "trial-cancelled event, so a reliable trial-to-paid conversion rate cannot be derived "
            "without adding that event to the billing lifecycle."
        ),
    }


async def workspace_billing_map(
    conn: AsyncConnection, org_ids: list[str]
) -> dict[str, dict[str, object]]:
    if not org_ids:
        return {}
    balances = (
        await conn.execute(
            text(
                "SELECT org_id, SUM(delta) AS balance FROM credit_ledger "
                "WHERE org_id::text = ANY(:ids) GROUP BY org_id"
            ),
            {"ids": org_ids},
        )
    ).mappings().all()
    return {
        str(row["org_id"]): {"balance": int(row["balance"] or 0)}
        for row in balances
    }
