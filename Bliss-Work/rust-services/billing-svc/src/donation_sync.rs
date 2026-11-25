//! Applying AEIV's donation state to `support_donations` (`app/donation_sync.py`, "Design 1").
//!
//! AEIV hosts the checkout and is the payment authority. Everything it says about a donation (each signed
//! `donation.*` event and the pull API) is the WHOLE current state plus a `version` that only goes up (1, 2, 3 ...
//! per donation; 0 while pending, pull API only). auth-svc verifies the signature and forwards the state to
//! `routes::donations_internal`; this module is the one place it is applied, so the rules cannot drift between
//! the two paths:
//!
//! * a donation becomes `completed` only from an AEIV status of `paid` (nothing here is reachable from a browser);
//! * an older or repeated version is `stale` (a delayed event cannot undo a newer one, a duplicate has no effect);
//! * the refund total only grows: a snapshot that would lower it is refused as `mismatch`;
//! * a snapshot whose amount, currency, organisation, user or AEIV order disagrees with what is stored is refused
//!   (`mismatch`) and logged: money or a state nobody can explain needs a person;
//! * donations of the earlier direct-Razorpay flow (`payment_provider = 'razorpay'`) are never touched by AEIV;
//! * every change writes an audit row (`support_donation_transitions`).
//!
//! The row lock (`FOR UPDATE`) serialises concurrent appliers, so the highest version wins however they interleave.
//!
//! Known differences from the Python validators (all of them REFUSE, none accepts what Python refuses):
//! integers beyond the `i64` range are `invalid` here (Python: `mismatch` or a 500); `paid_at` is accepted in the
//! ISO 8601 EXTENSIBLE forms (`YYYY-MM-DD[<sep>HH[:MM[:SS[.f]]]][Z|+HH[:MM[:SS]]]`), not in the compact basic
//! forms (`20270115T080005`) that `datetime.fromisoformat` of Python 3.13 also takes; a `paid_at` without a zone
//! is read as UTC; a `donation_id` must be a JSON string in one of the textual forms `uuid.UUID` takes.

use serde_json::{Map, Value};

use crate::donation_metrics;
use crate::log_event;
use crate::pyval::py_str;
use crate::store::StoreResult;
use crate::store::donations::{self, AppliedSnapshot, ApplyRow};
use crate::timeutil::{UtcTime, days_from_civil, days_in_month};
use bliss_db::Tx;

pub const CURRENCY: &str = "USD";
pub const EVENT_TYPES: [&str; 4] = [
    "donation.paid",
    "donation.partially_refunded",
    "donation.refunded",
    "donation.disputed",
];

/// AEIV's status vocabulary to ours. `paid` is the only one that means money was kept. AEIV announces no
/// `failed`; `pending` exists only in the pull API.
fn map_status(raw: &str, allow_pending: bool) -> Option<&'static str> {
    match raw {
        "paid" => Some("completed"),
        "partially_refunded" => Some("partially_refunded"),
        "refunded" => Some("refunded"),
        "disputed" => Some("disputed"),
        "pending" if allow_pending => Some("pending"),
        _ => None,
    }
}

/// AEIV sent something that is not a valid donation snapshot. Retrying cannot fix it.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidSnapshot(pub String);

fn invalid<T>(reason: impl Into<String>) -> Result<T, InvalidSnapshot> {
    Err(InvalidSnapshot(reason.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Event,
    Pull,
}

impl Trigger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Event => "event",
            Self::Pull => "pull",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    Unchanged,
    Stale,
    Mismatch,
    Orphaned,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::Unchanged => "unchanged",
            Self::Stale => "stale",
            Self::Mismatch => "mismatch",
            Self::Orphaned => "orphaned",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub donation_id: String,
    pub aeiv_order_id: Option<String>,
    /// Already mapped to OUR vocabulary.
    pub status: &'static str,
    pub amount_minor: i64,
    pub amount_refunded_minor: i64,
    pub payment_reference: Option<String>,
    pub paid_at: Option<UtcTime>,
    pub organization_ref: String,
    pub user_ref: String,
    pub version: i64,
}

/// `_int`: a real integer (not a bool, not a float, not a string) of at least `minimum`.
fn int_field(value: Option<&Value>, field: &str, minimum: i64) -> Result<i64, InvalidSnapshot> {
    match value {
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) if i >= minimum => Ok(i),
            _ => invalid(format!("{field} must be an integer >= {minimum}")),
        },
        _ => invalid(format!("{field} must be an integer >= {minimum}")),
    }
}

/// `_str`: absent or null is `None` when optional; otherwise a non-empty string of at most 128 characters.
fn str_field(
    value: Option<&Value>,
    field: &str,
    required: bool,
) -> Result<Option<String>, InvalidSnapshot> {
    match value {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(s)) if !s.is_empty() && s.chars().count() <= 128 => Ok(Some(s.clone())),
        _ => invalid(format!("{field} must be a short non-empty string")),
    }
}

/// `str(uuid.UUID(text))`: Python's textual forms (an optional `urn:uuid:`, braces and hyphens anywhere are
/// dropped, then exactly 32 hex digits), rendered canonically.
pub fn py_uuid(text: &str) -> Option<String> {
    let hex = text.replace("urn:", "").replace("uuid:", "");
    let hex: String = hex.trim_matches(['{', '}']).replace('-', "");
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let hex = hex.to_ascii_lowercase();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn digits(text: &str, len: usize) -> Option<i64> {
    if text.len() == len && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().ok()
    } else {
        None
    }
}

/// `datetime.fromisoformat(text.replace("Z", "+00:00"))` for the extensible ISO 8601 forms, as UTC.
pub fn parse_iso_datetime(text: &str) -> Option<UtcTime> {
    let text = text.replace('Z', "+00:00");
    if !text.is_ascii() || text.len() < 10 {
        return None;
    }
    let (date, rest) = text.split_at(10);
    let year = digits(&date[0..4], 4)?;
    let month = u32::try_from(digits(&date[5..7], 2)?).ok()?;
    let day = u32::try_from(digits(&date[8..10], 2)?).ok()?;
    if &date[4..5] != "-"
        || &date[7..8] != "-"
        || year < 1
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
    {
        return None;
    }
    let mut micros = days_from_civil(year, month, day) * 86_400 * 1_000_000;
    if rest.is_empty() {
        return Some(UtcTime::from_micros(micros));
    }
    // Any single character separates the date from the time (Python 3.11+).
    let time = &rest[1..];
    let (clock, zone) = match time.find(['+', '-']) {
        Some(i) => (&time[..i], Some(&time[i..])),
        None => (time, None),
    };
    let (hms, fraction) = match clock.split_once(['.', ',']) {
        Some((a, b)) => (a, Some(b)),
        None => (clock, None),
    };
    let mut parts = hms.split(':');
    let hour = digits(parts.next()?, 2)?;
    let minute = parts.next().map_or(Some(0), |p| digits(p, 2))?;
    let second = parts.next().map_or(Some(0), |p| digits(p, 2))?;
    if parts.next().is_some() || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let mut frac_micros = 0;
    if let Some(f) = fraction {
        if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Digits beyond microseconds are truncated.
        let kept: String = f.chars().take(6).collect();
        frac_micros = kept.parse::<i64>().ok()? * 10_i64.pow(6 - u32::try_from(kept.len()).ok()?);
    }
    micros += ((hour * 60 + minute) * 60 + second) * 1_000_000 + frac_micros;
    if let Some(zone) = zone {
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        let mut z = zone[1..].split(':');
        let zh = digits(z.next()?, 2)?;
        let zm = z.next().map_or(Some(0), |p| digits(p, 2))?;
        let zs = z.next().map_or(Some(0), |p| digits(p, 2))?;
        if z.next().is_some() || zh > 23 || zm > 59 || zs > 59 {
            return None;
        }
        micros -= sign * ((zh * 60 + zm) * 60 + zs) * 1_000_000;
    }
    Some(UtcTime::from_micros(micros))
}

/// `parse_snapshot`: validate the whole shape before anything is compared or written. `allow_pending` is true only
/// for the pull API; an event can never describe a pending donation.
pub fn parse_snapshot(
    data: &Map<String, Value>,
    allow_pending: bool,
) -> Result<Snapshot, InvalidSnapshot> {
    let donation_id = match data.get("donation_id") {
        Some(Value::String(s)) => py_uuid(s),
        _ => None,
    };
    let Some(donation_id) = donation_id else {
        return invalid("donation_id is not a UUID");
    };
    let status = match data.get("status") {
        Some(Value::String(raw)) => map_status(raw, allow_pending),
        _ => None,
    };
    let Some(status) = status else {
        return invalid("unknown or unsupported status");
    };
    if data.get("currency") != Some(&Value::String(CURRENCY.to_owned())) {
        return invalid("currency must be USD");
    }
    let amount = int_field(data.get("amount_minor"), "amount_minor", 1)?;
    let zero = Value::from(0);
    let refunded = int_field(
        Some(data.get("amount_refunded_minor").unwrap_or(&zero)),
        "amount_refunded_minor",
        0,
    )?;
    let version = int_field(
        data.get("version"),
        "version",
        if status == "pending" { 0 } else { 1 },
    )?;
    if refunded > amount {
        return invalid("amount_refunded_minor exceeds amount_minor");
    }
    // The contract's own invariants, so a contradictory snapshot is refused rather than half-believed.
    if (matches!(status, "completed" | "pending") && refunded != 0)
        || (status == "refunded" && refunded != amount)
        || (status == "partially_refunded" && !(0 < refunded && refunded < amount))
    {
        return invalid("status disagrees with amount_refunded_minor");
    }
    if status == "pending" && version != 0 {
        return invalid("a pending donation has version 0");
    }
    let paid_at = match data.get("paid_at") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = match value {
                Value::String(s) => s.clone(),
                other => py_str(other),
            };
            match parse_iso_datetime(&text) {
                Some(t) => Some(t),
                None => return invalid("paid_at is not a timestamp"),
            }
        }
    };
    Ok(Snapshot {
        donation_id,
        aeiv_order_id: str_field(
            data.get("aeiv_order_id"),
            "aeiv_order_id",
            status != "pending",
        )?,
        status,
        amount_minor: amount,
        amount_refunded_minor: refunded,
        payment_reference: str_field(data.get("payment_reference"), "payment_reference", false)?,
        paid_at,
        organization_ref: str_field(data.get("organization_ref"), "organization_ref", true)?
            .unwrap_or_default(),
        user_ref: str_field(data.get("user_ref"), "user_ref", true)?.unwrap_or_default(),
        version,
    })
}

/// The validation half of `POST /apply`: an event needs a supported event type; an event can never describe a
/// pending donation (only the pull API can).
pub fn validate(
    trigger: Trigger,
    event_type: Option<&str>,
    data: &Map<String, Value>,
) -> Result<Snapshot, InvalidSnapshot> {
    if trigger == Trigger::Event && !event_type.is_some_and(|t| EVENT_TYPES.contains(&t)) {
        return invalid("unsupported event type");
    }
    parse_snapshot(data, trigger == Trigger::Pull)
}

/// What `_apply` decides, before anything is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Orphaned,
    Refuse(&'static str),
    /// A pending snapshot: remember the AEIV order, never move the status.
    RememberOrder,
    Stale,
    Apply,
}

/// The pure part of `_apply`, in the legacy order of checks.
pub fn decide(row: Option<&ApplyRow>, snap: &Snapshot) -> Decision {
    let Some(row) = row else {
        return Decision::Orphaned;
    };
    if row.payment_provider != "aeiv" {
        return Decision::Refuse("not an AEIV-owned donation");
    }
    if snap.amount_minor != row.amount_minor
        || snap.organization_ref != row.org_id
        || snap.user_ref != row.user_id
    {
        return Decision::Refuse("amount, organisation or user differs from the stored donation");
    }
    if let (Some(incoming), Some(stored)) = (&snap.aeiv_order_id, &row.aeiv_order_id)
        && incoming != stored
    {
        return Decision::Refuse("AEIV order differs from the stored one");
    }
    if snap.status == "pending" {
        return Decision::RememberOrder;
    }
    if snap.version <= i64::from(row.aeiv_version) {
        return Decision::Stale;
    }
    if snap.amount_refunded_minor < row.amount_refunded_minor {
        return Decision::Refuse("refund total would decrease");
    }
    Decision::Apply
}

/// `apply_snapshot`: apply inside the caller's transaction (the caller commits). Never fails for a state it cannot
/// apply; only a database failure is an error.
pub async fn apply_snapshot(
    tx: &mut Tx,
    snap: &Snapshot,
    trigger: Trigger,
    event_id: Option<&str>,
) -> StoreResult<Outcome> {
    let outcome = apply(tx, snap, trigger, event_id).await?;
    donation_metrics::snapshot(outcome.as_str(), trigger.as_str());
    Ok(outcome)
}

fn refuse(snap: &Snapshot, trigger: Trigger, event_id: Option<&str>, reason: &str) -> Outcome {
    donation_metrics::snapshot_mismatch();
    log_event!(
        error,
        "aeiv_donation_snapshot_mismatch",
        donation_id = snap.donation_id,
        aeiv_status = snap.status,
        version = snap.version,
        trigger = trigger.as_str(),
        event_id = event_id,
        reason = reason
    );
    Outcome::Mismatch
}

async fn apply(
    tx: &mut Tx,
    snap: &Snapshot,
    trigger: Trigger,
    event_id: Option<&str>,
) -> StoreResult<Outcome> {
    let row = donations::lock_for_apply(tx, &snap.donation_id).await?;
    match decide(row.as_ref(), snap) {
        Decision::Orphaned => {
            log_event!(
                error,
                "aeiv_donation_snapshot_orphaned",
                donation_id = snap.donation_id,
                version = snap.version
            );
            Ok(Outcome::Orphaned)
        }
        Decision::Refuse(reason) => Ok(refuse(snap, trigger, event_id, reason)),
        Decision::RememberOrder => {
            donations::remember_order(tx, &snap.donation_id, snap.aeiv_order_id.as_deref()).await?;
            Ok(Outcome::Unchanged)
        }
        Decision::Stale => Ok(Outcome::Stale),
        Decision::Apply => {
            let from_status = row.map(|r| r.status).unwrap_or_default();
            let paid_at = snap.paid_at.map(UtcTime::isoformat);
            let applied = AppliedSnapshot {
                donation_id: &snap.donation_id,
                status: snap.status,
                version: snap.version,
                order: snap.aeiv_order_id.as_deref(),
                payment_reference: snap.payment_reference.as_deref(),
                amount_refunded_minor: snap.amount_refunded_minor,
                paid_at: paid_at.as_deref(),
            };
            donations::apply_update(tx, &applied).await?;
            donations::insert_transition(tx, &applied, &from_status, trigger.as_str(), event_id)
                .await?;
            Ok(Outcome::Applied)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "0190d7a2-0000-7000-8000-000000000001";
    const ORG: &str = "11111111-1111-1111-1111-111111111111";
    const MEMBER: &str = "33333333-3333-3333-3333-333333333333";
    const ORDER: &str = "ord_01J8Z3TESTVEC7R0000000000Q";

    fn snap_json(status: &str, version: i64, refunded: i64) -> Map<String, Value> {
        json!({
            "donation_id": ID, "aeiv_order_id": ORDER, "status": status, "amount_minor": 2500,
            "currency": "USD", "amount_refunded_minor": refunded, "payment_reference": "pay_TESTVECTOR0002",
            "paid_at": "2027-01-15T08:00:05.000Z", "organization_ref": ORG, "user_ref": MEMBER, "version": version
        })
        .as_object()
        .unwrap()
        .clone()
    }

    fn parsed(status: &str, version: i64, refunded: i64) -> Snapshot {
        parse_snapshot(&snap_json(status, version, refunded), false).unwrap()
    }

    fn row() -> ApplyRow {
        ApplyRow {
            status: "pending".into(),
            payment_provider: "aeiv".into(),
            amount_minor: 2500,
            org_id: ORG.into(),
            user_id: MEMBER.into(),
            aeiv_order_id: None,
            aeiv_version: 0,
            amount_refunded_minor: 0,
        }
    }

    fn rejects(mutate: impl FnOnce(&mut Map<String, Value>), allow_pending: bool) -> bool {
        let mut data = snap_json("paid", 1, 0);
        mutate(&mut data);
        parse_snapshot(&data, allow_pending).is_err()
    }

    #[test]
    fn a_paid_snapshot_parses_into_our_vocabulary() {
        let s = parsed("paid", 1, 0);
        assert_eq!(s.status, "completed");
        assert_eq!(s.amount_minor, 2500);
        assert_eq!(s.version, 1);
        assert_eq!(s.aeiv_order_id.as_deref(), Some(ORDER));
        assert_eq!(
            s.paid_at.map(UtcTime::isoformat).as_deref(),
            Some("2027-01-15T08:00:05+00:00")
        );
        assert_eq!(parsed("disputed", 2, 700).status, "disputed");
        assert_eq!(
            parsed("partially_refunded", 2, 700).status,
            "partially_refunded"
        );
        assert_eq!(parsed("refunded", 2, 2500).status, "refunded");
    }

    #[test]
    fn invalid_or_unsupported_payloads_are_refused() {
        // The legacy `test_invalid_or_unsupported_payloads_are_reported_invalid_and_change_nothing` matrix.
        assert!(rejects(
            |d| {
                d.insert("status".into(), json!("failed"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("status".into(), json!("pending"));
                d.insert("version".into(), json!(0));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("currency".into(), json!("INR"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_minor".into(), json!("2500"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_minor".into(), json!(25.5));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_minor".into(), json!(2500.0));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_minor".into(), json!(true));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_refunded_minor".into(), json!(9999));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_refunded_minor".into(), Value::Null);
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("status".into(), json!("refunded"));
                d.insert("amount_refunded_minor".into(), json!(100));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("status".into(), json!("partially_refunded"));
                d.insert("amount_refunded_minor".into(), json!(0));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("status".into(), json!("partially_refunded"));
                d.insert("amount_refunded_minor".into(), json!(2500));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("amount_refunded_minor".into(), json!(100));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("version".into(), json!(0));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("version".into(), json!("1"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("donation_id".into(), json!("not-a-uuid"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.remove("organization_ref");
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("user_ref".into(), json!(""));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("user_ref".into(), json!("x".repeat(129)));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("paid_at".into(), json!("yesterday"));
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.remove("aeiv_order_id");
            },
            false
        ));
        assert!(rejects(
            |d| {
                d.insert("payment_reference".into(), json!(""));
            },
            false
        ));
    }

    #[test]
    fn events_need_a_supported_event_type_and_pulls_do_not() {
        let data = snap_json("paid", 1, 0);
        assert!(validate(Trigger::Event, Some("donation.paid"), &data).is_ok());
        for bad in [
            Some("donation.failed"),
            Some("subscription.updated"),
            Some(""),
            None,
        ] {
            assert_eq!(
                validate(Trigger::Event, bad, &data),
                Err(InvalidSnapshot("unsupported event type".to_owned())),
                "{bad:?}"
            );
        }
        assert!(validate(Trigger::Pull, None, &data).is_ok());
        // the type is not matched against the status: a won dispute is announced as donation.paid
        let won = snap_json("partially_refunded", 4, 700);
        assert!(validate(Trigger::Event, Some("donation.paid"), &won).is_ok());
    }

    #[test]
    fn an_event_cannot_be_pending_but_a_pull_can() {
        let mut pending = snap_json("pending", 0, 0);
        pending.insert("payment_reference".into(), Value::Null);
        pending.insert("paid_at".into(), Value::Null);
        assert!(parse_snapshot(&pending, false).is_err());
        let s = parse_snapshot(&pending, true).unwrap();
        assert_eq!((s.status, s.version), ("pending", 0));
        // A pending donation has version 0 and no refund; its AEIV order is optional.
        pending.insert("version".into(), json!(1));
        assert!(parse_snapshot(&pending, true).is_err());
        pending.insert("version".into(), json!(0));
        pending.remove("aeiv_order_id");
        assert!(parse_snapshot(&pending, true).is_ok());
        pending.insert("amount_refunded_minor".into(), json!(1));
        assert!(parse_snapshot(&pending, true).is_err());
    }

    #[test]
    fn an_absent_refund_total_is_zero_and_an_absent_paid_at_is_none() {
        let mut data = snap_json("paid", 1, 0);
        data.remove("amount_refunded_minor");
        data.remove("paid_at");
        let s = parse_snapshot(&data, false).unwrap();
        assert_eq!((s.amount_refunded_minor, s.paid_at), (0, None));
    }

    #[test]
    fn uuid_forms_follow_python() {
        let canonical = "0190d7a2-0000-7000-8000-000000000001";
        assert_eq!(py_uuid(canonical).as_deref(), Some(canonical));
        assert_eq!(
            py_uuid("0190D7A2000070008000000000000001").as_deref(),
            Some(canonical)
        );
        assert_eq!(
            py_uuid(&format!("{{{canonical}}}")).as_deref(),
            Some(canonical)
        );
        assert_eq!(
            py_uuid(&format!("urn:uuid:{canonical}")).as_deref(),
            Some(canonical)
        );
        assert_eq!(py_uuid("not-a-uuid"), None);
        assert_eq!(py_uuid(""), None);
        assert_eq!(py_uuid("0190d7a2-0000-7000-8000-00000000000g"), None);
    }

    #[test]
    fn iso_datetimes_follow_fromisoformat() {
        let iso = |s: &str| parse_iso_datetime(s).map(UtcTime::isoformat);
        assert_eq!(
            iso("2027-01-15T08:00:05.000Z").as_deref(),
            Some("2027-01-15T08:00:05+00:00")
        );
        assert_eq!(
            iso("2027-01-15T08:00:05+05:30").as_deref(),
            Some("2027-01-15T02:30:05+00:00")
        );
        assert_eq!(
            iso("2027-01-15T08:00:05-01:00").as_deref(),
            Some("2027-01-15T09:00:05+00:00")
        );
        assert_eq!(
            iso("2027-01-15 08:00:05.123456789").as_deref(),
            Some("2027-01-15T08:00:05.123456+00:00")
        );
        assert_eq!(
            iso("2027-01-15").as_deref(),
            Some("2027-01-15T00:00:00+00:00")
        );
        assert_eq!(
            iso("2027-01-15T08").as_deref(),
            Some("2027-01-15T08:00:00+00:00")
        );
        assert_eq!(
            iso("2027-01-15T08:30").as_deref(),
            Some("2027-01-15T08:30:00+00:00")
        );
        for bad in [
            "yesterday",
            "",
            "2027-13-01T00:00:00Z",
            "2027-02-30",
            "2027-01-15T25:00:00Z",
            "2027-01-15T08:00:05+24:00",
            "2027-01-15T08:00:05.Z",
        ] {
            assert_eq!(iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn decisions_follow_the_legacy_order_of_checks() {
        let paid = parsed("paid", 1, 0);
        assert_eq!(decide(None, &paid), Decision::Orphaned);
        assert_eq!(decide(Some(&row()), &paid), Decision::Apply);

        // A legacy Razorpay donation is never touched, whatever AEIV sends.
        let mut legacy = row();
        legacy.payment_provider = "razorpay".into();
        assert_eq!(
            decide(Some(&legacy), &paid),
            Decision::Refuse("not an AEIV-owned donation")
        );

        // amount / organisation / user / order disagreements
        for mutate in [
            (|r: &mut ApplyRow| r.amount_minor = 2501) as fn(&mut ApplyRow),
            |r| r.org_id = "22222222-2222-2222-2222-222222222222".into(),
            |r| r.user_id = "44444444-4444-4444-4444-444444444444".into(),
        ] {
            let mut r = row();
            mutate(&mut r);
            assert!(matches!(decide(Some(&r), &paid), Decision::Refuse(_)));
        }
        let mut other_order = row();
        other_order.aeiv_order_id = Some("ord_SOMETHINGELSE".into());
        assert_eq!(
            decide(Some(&other_order), &paid),
            Decision::Refuse("AEIV order differs from the stored one")
        );
        let mut same_order = row();
        same_order.aeiv_order_id = Some(ORDER.into());
        assert_eq!(decide(Some(&same_order), &paid), Decision::Apply);
    }

    #[test]
    fn stale_versions_and_decreasing_refunds() {
        let mut applied = row();
        applied.aeiv_version = 3;
        applied.amount_refunded_minor = 1500;
        applied.status = "partially_refunded".into();
        // duplicate and older: stale, no side effects
        assert_eq!(
            decide(Some(&applied), &parsed("partially_refunded", 3, 1500)),
            Decision::Stale
        );
        assert_eq!(
            decide(Some(&applied), &parsed("paid", 1, 0)),
            Decision::Stale
        );
        // a higher version that would LOWER the refund total is refused
        assert_eq!(
            decide(Some(&applied), &parsed("partially_refunded", 4, 500)),
            Decision::Refuse("refund total would decrease")
        );
        // a snapshot REPLACES the total
        assert_eq!(
            decide(Some(&applied), &parsed("partially_refunded", 4, 2000)),
            Decision::Apply
        );
        assert_eq!(
            decide(Some(&applied), &parsed("refunded", 4, 2500)),
            Decision::Apply
        );
        // a dispute keeps the refund total; a won dispute returns to completed
        assert_eq!(
            decide(Some(&applied), &parsed("disputed", 4, 1500)),
            Decision::Apply
        );
    }

    #[test]
    fn a_pending_snapshot_never_moves_the_status_even_after_a_settled_one() {
        let mut pending = snap_json("pending", 0, 0);
        pending.insert("payment_reference".into(), Value::Null);
        pending.insert("paid_at".into(), Value::Null);
        let snap = parse_snapshot(&pending, true).unwrap();
        assert_eq!(decide(Some(&row()), &snap), Decision::RememberOrder);
        let mut settled = row();
        settled.status = "completed".into();
        settled.aeiv_version = 1;
        settled.aeiv_order_id = Some(ORDER.into());
        assert_eq!(decide(Some(&settled), &snap), Decision::RememberOrder);
        // a mismatching pending snapshot is still refused
        let mut wrong = row();
        wrong.amount_minor = 100;
        assert!(matches!(decide(Some(&wrong), &snap), Decision::Refuse(_)));
    }
}
