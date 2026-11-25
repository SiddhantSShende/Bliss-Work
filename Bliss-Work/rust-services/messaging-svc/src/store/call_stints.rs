//! `store/call_stints.go`: the keyset page of `call_participant_stints` behind `GET /internal/calls/stints` (the continuous
//! stretches a person spent in a call, maintained by a trigger on the presence transition, migration 0045). Cross-org by
//! design (the consumer is the usage/billing reader), so it reads under the system scope exactly as Go's `withBypass`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;

use super::Store;
use super::inbox::rfc3339_nano_from_micros;
use crate::apierror::StoreError;

const MICROS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.US'";

/// `CallStint` as the internal route renders it (`internalStint`: Go field order, `leftAt` is `null` while open).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CallStint {
    pub id: String,
    #[serde(rename = "callId")]
    pub call_id: String,
    #[serde(rename = "userId")]
    pub user_id: String,
    #[serde(rename = "orgId")]
    pub org_id: String,
    #[serde(rename = "callOrgId")]
    pub call_org_id: String,
    #[serde(rename = "joinedAt")]
    pub joined_at: String,
    #[serde(rename = "leftAt")]
    pub left_at: Option<String>,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
    pub origin: String,
}

/// One page plus the cursor echo and the server clock.
pub struct StintPage {
    pub stints: Vec<CallStint>,
    pub after_updated_at: String,
    pub server_now: String,
}

impl Store {
    /// `ListCallStints`: `limit` outside 1..=1000 is 500. `after_updated` is text already syntax-checked as RFC 3339 (or
    /// `None` for Go's zero time); PostgreSQL parses it, so a calendar-impossible date is a 500 here where Go says 400.
    pub async fn list_call_stints(
        &self,
        after_updated: Option<&str>,
        after_id: &str,
        limit: i64,
    ) -> Result<StintPage, StoreError> {
        let limit = if limit <= 0 || limit > 1000 {
            500
        } else {
            limit
        };
        let after = after_updated.unwrap_or("0001-01-01T00:00:00Z");
        let mut tx = self.begin_bypass().await?;
        let clock = sqlx::query(&format!(
            "SELECT to_char(now() AT TIME ZONE 'UTC', {MICROS}) AS server_now, \
                    to_char(($1::text::timestamptz) AT TIME ZONE 'UTC', {MICROS}) AS after_utc"
        ))
        .bind(after)
        .fetch_one(tx.conn())
        .await?;
        let rows = sqlx::query(&format!(
            "SELECT id::text AS id, call_id::text AS call_id, user_id::text AS user_id, org_id::text AS org_id, \
                    call_org_id::text AS call_org_id, \
                    to_char(joined_at AT TIME ZONE 'UTC', {MICROS}) AS joined, \
                    to_char(left_at AT TIME ZONE 'UTC', {MICROS}) AS left_text, \
                    to_char(updated_at AT TIME ZONE 'UTC', {MICROS}) AS updated, origin \
               FROM call_participant_stints \
              WHERE (updated_at, id) > ($1::text::timestamptz, $2::text::uuid) \
              ORDER BY updated_at, id LIMIT $3"
        ))
        .bind(after)
        .bind(after_id)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
        let mut stints = Vec::with_capacity(rows.len());
        for row in rows {
            let left: Option<String> = row.try_get("left_text")?;
            stints.push(CallStint {
                id: row.try_get("id")?,
                call_id: row.try_get("call_id")?,
                user_id: row.try_get("user_id")?,
                org_id: row.try_get("org_id")?,
                call_org_id: row.try_get("call_org_id")?,
                joined_at: rfc3339_nano_from_micros(&row.try_get::<String, _>("joined")?),
                left_at: left.map(|text| rfc3339_nano_from_micros(&text)),
                updated_at: rfc3339_nano_from_micros(&row.try_get::<String, _>("updated")?),
                origin: row.try_get("origin")?,
            });
        }
        tx.commit().await?;
        Ok(StintPage {
            stints,
            after_updated_at: rfc3339_nano_from_micros(&clock.try_get::<String, _>("after_utc")?),
            server_now: rfc3339_nano_from_micros(&clock.try_get::<String, _>("server_now")?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stint_json_matches_the_go_dto() {
        let open = CallStint {
            id: "i".into(),
            call_id: "c".into(),
            user_id: "u".into(),
            org_id: "o".into(),
            call_org_id: "co".into(),
            joined_at: "2026-01-02T03:04:05.5Z".into(),
            left_at: None,
            updated_at: "2026-01-02T03:04:05.5Z".into(),
            origin: "trigger".into(),
        };
        assert_eq!(
            serde_json::to_string(&open).unwrap(),
            r#"{"id":"i","callId":"c","userId":"u","orgId":"o","callOrgId":"co","joinedAt":"2026-01-02T03:04:05.5Z","leftAt":null,"updatedAt":"2026-01-02T03:04:05.5Z","origin":"trigger"}"#
        );
    }
}
