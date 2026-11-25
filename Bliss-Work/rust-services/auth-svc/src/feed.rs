//! Reconciliation (`billing/reconcile.py`): closes the gap when a webhook is missed or delayed.
//!
//! Everything pulled goes through the SAME store+apply path as a webhook (unique event id, version check), so a replay is harmless. The pull has its
//! own progress tables, and what a webhook delivered never says how far the feed was read:
//!
//! * `billing_feed_checkpoints` (0037): the FORWARD read;
//! * `billing_feed_replay` (0038): the LATE-REPLAY pass over the lookback window.
//!
//! Neither table can move the other, so one can never make the other skip an event.
//!
//! AEIV's contract (verified): `after` takes only an event id, and `next_cursor` is the id of the page's last event. There is no opaque cursor;
//! `feed_seq` is AEIV-internal and is never sent. The id is sent exactly as stored.
//!
//! Also here: [`reconcile_donations`] (ask AEIV about donations still `pending` and hand each snapshot to billing-svc).
//!
//! STATUS: pure helpers are unit-tested; the SQL and the page walk are unverified without a real PostgreSQL and AEIV.

use serde_json::{Map, Value, json};
use sqlx::Row;

use crate::aeiv::{self, AeivError};
use crate::billing_svc::{self, BillingSvcError};
use crate::dbx;
use crate::error::ApiErr;
use crate::state::AppState;

/// Forward pages per run (100 events each); the next run resumes from the checkpoint.
pub const MAX_PAGES: usize = 20;
/// Replay pages per run; the next run resumes the same pass from `billing_feed_replay`.
pub const REPLAY_MAX_PAGES: usize = 10;
/// `400` codes that mean "AEIV does not accept THIS cursor". Any other 400 (bad limit, bad filter...) is a bug in the request, not in the cursor,
/// and must surface instead of being "recovered" from.
pub const CURSOR_ERRORS: [&str; 2] = ["invalid_cursor", "unknown_cursor"];

/// Why a feed pass stopped: AEIV (the run is `degraded`) or this service's own database (the run is `failed`).
#[derive(Debug)]
pub enum FeedError {
    Aeiv(AeivError),
    Db(ApiErr),
}

impl From<AeivError> for FeedError {
    fn from(e: AeivError) -> Self {
        Self::Aeiv(e)
    }
}

impl From<ApiErr> for FeedError {
    fn from(e: ApiErr) -> Self {
        Self::Db(e)
    }
}

impl From<sqlx::Error> for FeedError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e.into())
    }
}

impl From<bliss_db::DbError> for FeedError {
    fn from(e: bliss_db::DbError) -> Self {
        Self::Db(e.into())
    }
}

/// `^evt_[0-9A-HJKMNP-TV-Z]{26}$` (an `evt_` id as AEIV issues them; Python's `$` also accepts one trailing newline).
pub fn is_event_id(s: &str) -> bool {
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.strip_prefix("evt_").is_some_and(|rest| {
        rest.len() == 26
            && rest
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'H' | b'J' | b'K' | b'M' | b'N' | b'P'..=b'T' | b'V'..=b'Z'))
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct FeedResult {
    /// New events stored and applied this run.
    pub applied: usize,
    /// Pages read this run (forward + replay).
    pub pages: usize,
    /// New events found BEHIND the checkpoint (committed late, or missed earlier).
    pub late: usize,
    /// Times AEIV refused a cursor and the read restarted from the feed's beginning.
    pub cursor_resets: usize,
    pub forward_pages: usize,
    /// False: the page budget ran out while AEIV still had more pages.
    pub forward_complete: bool,
    pub replay_pages: usize,
    /// False: a replay pass is still in progress (budget ran out); it resumes next run.
    pub replay_complete: bool,
    pub replay_passes_finished: usize,
}

impl Default for FeedResult {
    fn default() -> Self {
        Self {
            applied: 0,
            pages: 0,
            late: 0,
            cursor_resets: 0,
            forward_pages: 0,
            forward_complete: true,
            replay_pages: 0,
            replay_complete: true,
            replay_passes_finished: 0,
        }
    }
}

impl FeedResult {
    /// Events may remain unread: the run must not be reported as a healthy synchronization.
    pub fn incomplete(&self) -> bool {
        !(self.forward_complete && self.replay_complete)
    }

    /// What `billing_sync_runs.stats.feed` records (legacy key order).
    pub fn stats(&self) -> Value {
        json!({"pages": self.pages, "late": self.late, "cursor_resets": self.cursor_resets,
               "forward_pages": self.forward_pages, "forward_complete": self.forward_complete,
               "replay_pages": self.replay_pages, "replay_complete": self.replay_complete,
               "replay_passes_finished": self.replay_passes_finished, "incomplete": self.incomplete()})
    }
}

/// The page's well-formed envelopes (an `evt_` id as AEIV issues them). A page that has events but none usable, whose last event is the cursor we
/// asked after, that claims more pages without any event, or whose `next_cursor` is not its last event's id (the contract says it is) cannot
/// advance the read safely: an error (`502 bad_response`), not "nothing new".
pub fn usable(page: &Value, after: Option<&str>) -> Result<Vec<Value>, AeivError> {
    let bad = || AeivError {
        status: 502,
        code: "bad_response".into(),
    };
    let raw = page
        .get("events")
        .and_then(Value::as_array)
        .ok_or_else(bad)?;
    let evs: Vec<Value> = raw
        .iter()
        .filter(|e| e.get("id").and_then(Value::as_str).is_some_and(is_event_id))
        .cloned()
        .collect();
    let last = raw
        .last()
        .and_then(|e| e.as_object())
        .and_then(|o| o.get("id"));
    let nxt = page.get("next_cursor").filter(|v| !v.is_null());
    let last_usable = evs.last().and_then(|e| e.get("id")).and_then(Value::as_str);
    let has_more = page.get("has_more").is_some_and(bliss_authz::truthy);
    if (!raw.is_empty() && evs.is_empty())
        || (last_usable.is_some() && last_usable == after)
        || (has_more && evs.is_empty())
        || (!raw.is_empty() && nxt.is_some_and(|n| Some(n) != last))
    {
        return Err(bad());
    }
    Ok(evs)
}

fn event_id(e: &Value) -> String {
    e.get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// `pull_events`: replay AEIV's events feed; returns how many new events were applied. See [`pull_feed`].
pub async fn pull_events(state: &AppState) -> Result<usize, FeedError> {
    Ok(pull_feed(state).await?.applied)
}

/// Read the shared events feed (subscription AND donation events) in two passes.
///
/// FORWARD: resume after the checkpoint, i.e. the last event id a previous PULL recorded. The checkpoint lives in `billing_feed_checkpoints`,
/// written in the same transaction as the page it names, and is never moved by a webhook: an event that arrived by webhook is still read again when
/// the feed reaches it (the inbox deduplicates by event id, so nothing is applied twice). AEIV's feed is commit-ordered, so an event that commits
/// late is served AFTER the checkpoint and this read finds it.
///
/// REPLAY (redundancy): re-read the window from the checkpoint recorded at least `AEIV_FEED_LOOKBACK_MINUTES` ago up to the head the pass started
/// from. A pass is persistent (`billing_feed_replay`): each page advances it in the transaction that stores the page, a run that spends its budget
/// leaves the pass where it is, and the next run resumes it. Only when a pass has finished does a later run start a new one.
///
/// Spending a page budget while AEIV still has pages is reported ([`FeedResult::incomplete`]), never as success. A cursor AEIV refuses never wedges
/// the feed: the read restarts from the beginning, which is safe because of the deduplication. Any other failure propagates and every checkpoint
/// stays where the last committed page left it.
pub async fn pull_feed(state: &AppState) -> Result<FeedResult, FeedError> {
    let mut res = FeedResult::default();
    let (head, anchor) = checkpoints(state).await?;
    res.forward_complete = walk(state, &mut res, head.clone(), MAX_PAGES, false, None).await?;
    if res.cursor_resets > 0 && res.forward_complete {
        clear_replay(state).await?; // the whole feed was just re-read: nothing is left for a pass to find
    } else {
        replay(state, &mut res, head, anchor).await?;
    }
    prune_checkpoints(state).await?;
    Ok(res)
}

#[derive(Clone, Debug, PartialEq)]
struct ReplayState {
    position: Option<String>,
    target: String,
}

/// Resume the pass in progress, or start one when the lookback window has something to re-read.
async fn replay(
    state: &AppState,
    res: &mut FeedResult,
    head: Option<String>,
    anchor: Option<String>,
) -> Result<(), FeedError> {
    let pass = match replay_state(state).await? {
        Some(p) => p,
        None => {
            // `anchor` None = no checkpoint is old enough yet, so the window reaches back to the feed's beginning.
            let Some(head) = head else { return Ok(()) };
            if anchor.as_deref() == Some(head.as_str()) {
                return Ok(());
            }
            start_replay(state, anchor.as_deref(), &head).await?;
            ReplayState {
                position: anchor,
                target: head,
            }
        }
    };
    let before = res.late;
    res.replay_complete = walk(
        state,
        res,
        pass.position,
        REPLAY_MAX_PAGES,
        true,
        Some(pass.target),
    )
    .await?;
    if res.replay_complete {
        res.replay_passes_finished += 1;
    } else if res.late > before {
        tracing::warn!(
            late_this_run = res.late - before,
            "aeiv_feed_replay_in_progress"
        );
    }
    Ok(())
}

/// `(newest cursor = where the forward read resumes, replay anchor)`. The anchor is the newest cursor recorded at least the lookback ago, `None`
/// if every checkpoint is younger than that.
pub async fn checkpoints(state: &AppState) -> Result<(Option<String>, Option<String>), FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let head: Option<String> =
        sqlx::query_scalar("SELECT cursor FROM billing_feed_checkpoints ORDER BY id DESC LIMIT 1")
            .fetch_optional(tx.conn())
            .await?;
    let old: Option<String> = sqlx::query_scalar(
        "SELECT cursor FROM billing_feed_checkpoints WHERE recorded_at <= now() - make_interval(mins => $1::int) ORDER BY id DESC LIMIT 1",
    )
    .bind(lookback_minutes(state))
    .fetch_optional(tx.conn())
    .await?;
    tx.commit().await?;
    Ok((head, old))
}

fn lookback_minutes(state: &AppState) -> i32 {
    i32::try_from(state.settings.aeiv_feed_lookback_minutes).unwrap_or(120)
}

/// Keep the replay anchor and everything newer; older rows can never be used again.
async fn prune_checkpoints(state: &AppState) -> Result<(), FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    sqlx::query(
        "DELETE FROM billing_feed_checkpoints WHERE id < COALESCE((SELECT max(id) FROM billing_feed_checkpoints \
         WHERE recorded_at <= now() - make_interval(mins => $1::int)), 0)",
    )
    .bind(lookback_minutes(state))
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn replay_state(state: &AppState) -> Result<Option<ReplayState>, FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    let row = sqlx::query("SELECT anchor, position, target FROM billing_feed_replay")
        .fetch_optional(tx.conn())
        .await?;
    tx.commit().await?;
    row.map(|r| {
        let anchor: Option<String> = r.try_get("anchor")?;
        let position: Option<String> = r.try_get("position")?;
        Ok(ReplayState {
            position: position.filter(|p| !p.is_empty()).or(anchor),
            target: r.try_get("target")?,
        })
    })
    .transpose()
    .map_err(|e: sqlx::Error| e.into())
}

async fn start_replay(state: &AppState, anchor: Option<&str>, head: &str) -> Result<(), FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    sqlx::query(
        "INSERT INTO billing_feed_replay (anchor, position, target) VALUES ($1, NULL, $2) ON CONFLICT (singleton) DO NOTHING",
    )
    .bind(anchor)
    .bind(head)
    .execute(tx.conn())
    .await?;
    tx.commit().await?;
    Ok(())
}

async fn clear_replay(state: &AppState) -> Result<(), FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    sqlx::query("DELETE FROM billing_feed_replay")
        .execute(tx.conn())
        .await?;
    tx.commit().await?;
    Ok(())
}

/// AEIV refuses this cursor: drop it from the progress that holds it (the read restarts from the beginning).
async fn forget_cursor(state: &AppState, cursor: &str, replay: bool) -> Result<(), FeedError> {
    let mut tx = dbx::begin_bypass(&state.db).await?;
    if replay {
        sqlx::query(
            "UPDATE billing_feed_replay SET anchor = NULL, position = NULL, updated_at = now()",
        )
        .execute(tx.conn())
        .await?;
    } else {
        sqlx::query("DELETE FROM billing_feed_checkpoints WHERE cursor = $1")
            .bind(cursor)
            .execute(tx.conn())
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Page through the feed from `after`; `true` iff the end was reached within `max_pages` (`false` = budget spent, more pages may remain). Per
/// page, ONE transaction stores the new events and records the progress: the page's last id as the next forward checkpoint, or the replay pass's
/// new position -- and ends the pass (deletes its row) when this is its last page. Events are applied after it commits, and an event that is
/// stored but not yet applied is retried by the worker, so a crash loses nothing.
async fn walk(
    state: &AppState,
    res: &mut FeedResult,
    mut after: Option<String>,
    max_pages: usize,
    replay: bool,
    stop_at: Option<String>,
) -> Result<bool, FeedError> {
    let mut reset_used = false;
    for _ in 0..max_pages {
        let page = match aeiv::get_events(state, after.as_deref(), None, 100).await {
            Ok(p) => p,
            Err(e) => {
                if let Some(cursor) = after.clone().filter(|_| {
                    e.status == 400 && CURSOR_ERRORS.contains(&e.code.as_str()) && !reset_used
                }) {
                    // Alert; AEIV lost or never had it.
                    tracing::error!(cursor = %cursor.chars().take(64).collect::<String>(), code = %e.code, replay = replay, "aeiv_feed_cursor_refused");
                    forget_cursor(state, &cursor, replay).await?;
                    after = None;
                    reset_used = true;
                    res.cursor_resets += 1;
                    continue;
                }
                return Err(e.into());
            }
        };
        let evs = usable(&page, after.as_deref())?;
        let has_more = page.get("has_more").is_some_and(bliss_authz::truthy);
        let done = !has_more
            || stop_at.as_deref().is_some_and(|s| {
                evs.iter()
                    .any(|e| e.get("id").and_then(Value::as_str) == Some(s))
            });
        let mut fresh: Vec<String> = Vec::new();
        let mut tx = dbx::begin_bypass(&state.db).await?;
        for env in &evs {
            if aeiv::store_event(&mut tx, env, "pulled").await? {
                fresh.push(event_id(env));
            }
        }
        if !replay && !evs.is_empty() {
            sqlx::query("INSERT INTO billing_feed_checkpoints (cursor) VALUES ($1)")
                .bind(evs.last().map(event_id))
                .execute(tx.conn())
                .await?;
        } else if replay && done {
            sqlx::query("DELETE FROM billing_feed_replay")
                .execute(tx.conn())
                .await?;
        } else if replay && !evs.is_empty() {
            sqlx::query(
                "UPDATE billing_feed_replay SET position = $1, pages_read = pages_read + 1, late_found = late_found + $2, updated_at = now()",
            )
            .bind(evs.last().map(event_id))
            .bind(i32::try_from(fresh.len()).unwrap_or(i32::MAX))
            .execute(tx.conn())
            .await?;
        }
        tx.commit().await?;
        res.pages += 1;
        if replay {
            res.replay_pages += 1;
        } else {
            res.forward_pages += 1;
        }
        for id in &fresh {
            aeiv::process_event(state, id).await;
        }
        res.applied += fresh.len();
        if replay && !fresh.is_empty() {
            res.late += fresh.len();
            tracing::warn!(count = fresh.len(), event_ids = ?fresh.iter().take(10).collect::<Vec<_>>(), "aeiv_feed_late_events");
        }
        if let Some(last) = evs.last() {
            after = Some(event_id(last));
        }
        if done {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Ask AEIV about donations that are still `pending` after a few minutes (the webhook may have been missed) and hand each authoritative snapshot to
/// billing-svc, which applies it by version -- the same path a webhook takes. Missed events of other kinds (refunds, disputes) come back through
/// [`pull_events`], which replays the shared events feed, donation events included.
///
/// One donation's failure never blocks the others: only a problem that would hit EVERY call (bad credentials, AEIV or billing-svc unavailable,
/// rate limited) ends the pass, and the next run retries. An unavailable API is never read as a payment result. Returns counts for the run ledger.
pub async fn reconcile_donations(state: &AppState) -> Map<String, Value> {
    let s = &state.settings;
    let pending = match billing_svc::list_pending(
        s,
        s.donation_reconcile_min_age_minutes,
        s.donation_reconcile_max_age_days,
        s.donation_reconcile_batch,
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            tracing::error!(status = e.status, "billing_sync_donation_list_failed");
            return DonationStats {
                errors: 1,
                stopped: Some("billing_svc"),
                ..DonationStats::default()
            }
            .to_map();
        }
    };
    let mut st = DonationStats::default();
    for d in &pending {
        let donation_id = d.get("id").map(bliss_authz::py_str).unwrap_or_default();
        st.checked += 1;
        let snap = match aeiv::get_donation(state, &donation_id).await {
            Ok(snap) => snap,
            Err(e) => {
                st.errors += 1;
                tracing::error!(donation_id = %donation_id, status = e.status, code = %e.code, "billing_sync_donation_pull_failed");
                if e.status != 400 {
                    // 400 = this id is bad; anything else (401/429/5xx/unreachable) hits every call.
                    st.stopped = Some("aeiv");
                    break;
                }
                continue;
            }
        };
        match donation_step(state, &donation_id, snap, &mut st).await {
            Ok(()) => {}
            Err(e) => {
                st.errors += 1;
                tracing::error!(donation_id = %donation_id, status = e.status, "billing_sync_donation_apply_failed");
                if e.transient() {
                    st.stopped = Some("billing_svc");
                    break;
                }
            }
        }
    }
    st.to_map()
}

async fn donation_step(
    state: &AppState,
    donation_id: &str,
    snap: Option<Value>,
    st: &mut DonationStats,
) -> Result<(), BillingSvcError> {
    match snap {
        None => st.not_started += 1, // the donor never reached AEIV's page
        Some(s) if s.get("status").and_then(Value::as_str) == Some("pending") => {
            st.still_pending += 1;
        }
        Some(s) => {
            let outcome =
                billing_svc::apply_snapshot(&state.settings, "pull", &s, None, None).await?;
            if matches!(outcome.as_str(), "applied" | "unchanged" | "stale") {
                st.applied += usize::from(outcome == "applied");
            } else {
                // mismatch / orphaned / invalid: needs a person; billing-svc already logged why.
                st.unapplied += 1;
                tracing::error!(donation_id = donation_id, outcome = %outcome, "billing_sync_donation_unapplied");
            }
        }
    }
    Ok(())
}

/// The counters of one donation pass (`stats.donations`).
#[derive(Default, Clone, Debug, PartialEq)]
pub struct DonationStats {
    pub checked: usize,
    pub applied: usize,
    pub still_pending: usize,
    pub not_started: usize,
    pub unapplied: usize,
    pub errors: usize,
    pub stopped: Option<&'static str>,
}

impl DonationStats {
    /// Legacy key order.
    pub fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        for (k, v) in [
            ("checked", self.checked),
            ("applied", self.applied),
            ("still_pending", self.still_pending),
            ("not_started", self.not_started),
            ("unapplied", self.unapplied),
            ("errors", self.errors),
        ] {
            m.insert(k.to_owned(), json!(v));
        }
        m.insert("stopped".to_owned(), json!(self.stopped));
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const E1: &str = "evt_01J8Z3TESTVEC7R0000000000Q";
    const E2: &str = "evt_01J8Z3TESTVEC7R0000000001Q";

    fn ev(id: &str) -> Value {
        json!({"id": id, "type": "donation.paid", "data": {}})
    }

    fn err_of(r: Result<Vec<Value>, AeivError>) -> (u16, String) {
        let e = r.unwrap_err();
        (e.status, e.code)
    }

    #[test]
    fn event_ids_are_aeivs_crockford_ulids_with_the_evt_prefix() {
        assert!(is_event_id(E1));
        assert!(is_event_id("evt_00000000000000000000000000"));
        for bad in [
            "snap_sub_A_1",
            "evt_AEIV_never_heard_of_this",
            "evt_",
            "evt_01J8Z3TESTVEC7R0000000000", // 25 chars
            "evt_01J8Z3TESTVEC7R0000000000QQ",
            "evt_01J8Z3TESTVEC7R000000000IL", // I and L are not Crockford
            "evt_01J8Z3TESTVEC7R000000000OU",
            "evt_01j8z3testvec7r0000000000q", // lower case
            "EVT_01J8Z3TESTVEC7R0000000000Q",
        ] {
            assert!(!is_event_id(bad), "{bad}");
        }
    }

    #[test]
    fn a_normal_page_is_returned_whole_and_filters_out_junk() {
        let page = json!({"events": [ev(E1), {"type": "no id"}, "junk", 7, ev(E2)], "next_cursor": E2, "has_more": false});
        let evs = usable(&page, None).expect("ok");
        assert_eq!(
            evs.iter().map(event_id).collect::<Vec<_>>(),
            vec![E1.to_owned(), E2.to_owned()]
        );
    }

    #[test]
    fn an_empty_page_is_nothing_new_but_only_if_it_claims_nothing_more() {
        assert!(
            usable(
                &json!({"events": [], "next_cursor": null, "has_more": false}),
                Some(E1)
            )
            .unwrap()
            .is_empty()
        );
        assert!(usable(&json!({"events": []}), None).unwrap().is_empty());
        assert_eq!(
            err_of(usable(&json!({"events": [], "has_more": true}), None)),
            (502, "bad_response".to_owned())
        );
    }

    #[test]
    fn pages_that_cannot_advance_the_read_are_errors_not_empty_feeds() {
        // events but none usable
        assert_eq!(
            err_of(usable(
                &json!({"events": [{"type": "no id"}, "junk", 7]}),
                None
            ))
            .0,
            502
        );
        // the only usable event is the cursor we asked after (the feed would loop)
        assert_eq!(
            err_of(usable(
                &json!({"events": [ev(E1)], "next_cursor": E1}),
                Some(E1)
            ))
            .0,
            502
        );
        // next_cursor is not the last event's id
        assert_eq!(
            err_of(usable(
                &json!({"events": [ev(E1), ev(E2)], "next_cursor": E1}),
                None
            ))
            .0,
            502
        );
        assert_eq!(
            err_of(usable(&json!({"events": [ev(E1)], "next_cursor": 5}), None)).0,
            502
        );
        // events missing / not a list
        assert_eq!(err_of(usable(&json!({"has_more": false}), None)).0, 502);
        assert_eq!(err_of(usable(&json!({"events": "nope"}), None)).0, 502);
        // a null next_cursor with events is tolerated (only a present, different one is wrong)
        assert!(usable(&json!({"events": [ev(E1)], "next_cursor": null}), None).is_ok());
    }

    #[test]
    fn an_event_that_repeats_the_cursor_is_fine_when_it_is_not_the_last() {
        let page = json!({"events": [ev(E1), ev(E2)], "next_cursor": E2});
        assert_eq!(usable(&page, Some(E1)).unwrap().len(), 2);
    }

    #[test]
    fn the_run_ledger_feed_stats_match_the_legacy_keys_and_order() {
        let mut r = FeedResult::default();
        assert!(!r.incomplete());
        assert_eq!(
            r.stats(),
            json!({"pages": 0, "late": 0, "cursor_resets": 0, "forward_pages": 0, "forward_complete": true,
                   "replay_pages": 0, "replay_complete": true, "replay_passes_finished": 0, "incomplete": false})
        );
        let keys: Vec<String> = r.stats().as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "pages",
                "late",
                "cursor_resets",
                "forward_pages",
                "forward_complete",
                "replay_pages",
                "replay_complete",
                "replay_passes_finished",
                "incomplete"
            ]
        );
        r.replay_complete = false;
        assert!(r.incomplete());
        assert_eq!(r.stats()["incomplete"], true);
        r.replay_complete = true;
        r.forward_complete = false;
        assert!(r.incomplete());
    }

    #[test]
    fn donation_stats_render_in_legacy_order() {
        let st = DonationStats {
            checked: 3,
            applied: 1,
            stopped: Some("aeiv"),
            errors: 1,
            ..DonationStats::default()
        };
        let m = st.to_map();
        assert_eq!(
            m.keys().cloned().collect::<Vec<_>>(),
            [
                "checked",
                "applied",
                "still_pending",
                "not_started",
                "unapplied",
                "errors",
                "stopped"
            ]
        );
        assert_eq!(m["stopped"], "aeiv");
        assert_eq!(DonationStats::default().to_map()["stopped"], Value::Null);
    }

    #[test]
    fn cursor_errors_are_exactly_the_two_cursor_codes() {
        assert!(
            CURSOR_ERRORS.contains(&"invalid_cursor") && CURSOR_ERRORS.contains(&"unknown_cursor")
        );
        assert!(!CURSOR_ERRORS.contains(&"invalid_limit"));
        assert_eq!((MAX_PAGES, REPLAY_MAX_PAGES), (20, 10));
    }
}
