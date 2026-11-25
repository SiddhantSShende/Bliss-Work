//! The `user_projection` mirror and consumer dedup, ports of `internal/store/outbox_projection.go`,
//! `outbox_dedup.go`, `channels.go` (`cachedUserNames`, `usernames`, `verifyMembersInOrg`) and `calls.go`
//! (`requireSameOrgUser`).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;

use bliss_db::Tx;
use serde::{Deserialize, Serialize};
use sqlx::Row;
use uuid::Uuid;

use super::{Store, USER_CACHE_TTL_SECONDS};
use crate::apierror::StoreError;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Names {
    pub username: String,
    pub display_name: String,
}

#[derive(Serialize, Deserialize)]
struct CachedName {
    #[serde(rename = "u")]
    username: String,
    #[serde(rename = "d")]
    display_name: String,
}

/// `readcache.UserKey`: org first, so one organisation's cache can be scanned by prefix.
pub fn user_cache_key(org: &str, user: &str) -> String {
    format!("mc:up:{org}:{user}")
}

impl Store {
    /// `cachedUserNames`: a Redis hit, else the projection (`("","")` for an unknown user, which IS cached).
    /// Redis errors are misses (the cache can only ever remove load).
    pub async fn cached_user_names(
        &self,
        tx: &mut Tx,
        org: Uuid,
        user: Uuid,
    ) -> Result<Names, StoreError> {
        let key = user_cache_key(&org.to_string(), &user.to_string());
        if let Some(cache) = &self.cache
            && let Ok(Some(raw)) = cache.get(&key).await
            && let Ok(hit) = serde_json::from_str::<CachedName>(&raw)
        {
            return Ok(Names {
                username: hit.username,
                display_name: hit.display_name,
            });
        }
        let names = user_names(tx, user).await?;
        if let Some(cache) = &self.cache {
            let value = serde_json::to_string(&CachedName {
                username: names.username.clone(),
                display_name: names.display_name.clone(),
            })
            .unwrap_or_default();
            let _ = cache
                .set_with_expiry(&key, &value, USER_CACHE_TTL_SECONDS)
                .await;
        }
        Ok(names)
    }

    /// `UpsertUser`: `user.created` from auth-svc. Cross-org consumer, so BYPASS scope. An empty email never blanks
    /// an address a backfill already wrote (`NULLIF` + `COALESCE`). The cache entry is dropped AFTER the commit.
    pub async fn upsert_user(
        &self,
        user: Uuid,
        org: Uuid,
        username: &str,
        display_name: &str,
        email: &str,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "INSERT INTO user_projection (user_id, org_id, username, display_name, email) \
             VALUES ($1, $2, $3, $4, NULLIF(lower($5), '')) \
             ON CONFLICT (user_id) DO UPDATE \
             SET org_id = EXCLUDED.org_id, username = EXCLUDED.username, display_name = EXCLUDED.display_name, \
                 email = COALESCE(EXCLUDED.email, user_projection.email)",
        )
        .bind(user)
        .bind(org)
        .bind(username)
        .bind(display_name)
        .bind(email)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        if let Some(cache) = &self.cache {
            let _ = cache
                .del(&user_cache_key(&org.to_string(), &user.to_string()))
                .await;
        }
        Ok(())
    }

    /// `SetUserActive`: the row is never deleted (history keeps rendering names); the cache holds only names, so it
    /// is deliberately not invalidated.
    pub async fn set_user_active(&self, user: Uuid, active: bool) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        sqlx::query("UPDATE user_projection SET active = $2 WHERE user_id = $1")
            .bind(user)
            .bind(active)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `IsConsumed` / `MarkConsumed` for the `auth.events` group (`consumed_events`, no org, no RLS).
    pub async fn is_consumed(&self, event_id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM consumed_events WHERE event_id = $1)")
                .bind(event_id)
                .fetch_one(tx.conn())
                .await?;
        tx.commit().await?;
        Ok(exists)
    }

    pub async fn mark_consumed(&self, event_id: Uuid) -> Result<bool, StoreError> {
        let mut tx = self.begin_bypass().await?;
        let done = sqlx::query(
            "INSERT INTO consumed_events (event_id) VALUES ($1) ON CONFLICT DO NOTHING",
        )
        .bind(event_id)
        .execute(tx.conn())
        .await?
        .rows_affected();
        tx.commit().await?;
        Ok(done > 0)
    }
}

/// `userNames`: `("","")` when there is no projection row.
pub async fn user_names(tx: &mut Tx, user: Uuid) -> Result<Names, StoreError> {
    let row = sqlx::query(
        "SELECT COALESCE(username, '') AS username, COALESCE(display_name, '') AS display_name \
           FROM user_projection WHERE user_id = $1",
    )
    .bind(user)
    .fetch_optional(tx.conn())
    .await?;
    Ok(match row {
        Some(row) => Names {
            username: row.try_get("username")?,
            display_name: row.try_get("display_name")?,
        },
        None => Names::default(),
    })
}

/// `usernames`: the batch form, one round trip.
pub async fn usernames(tx: &mut Tx, users: &[Uuid]) -> Result<HashMap<Uuid, Names>, StoreError> {
    let mut out = HashMap::with_capacity(users.len());
    if users.is_empty() {
        return Ok(out);
    }
    let rows = sqlx::query(
        "SELECT user_id, COALESCE(username, '') AS username, COALESCE(display_name, '') AS display_name \
           FROM user_projection WHERE user_id = ANY($1)",
    )
    .bind(users)
    .fetch_all(tx.conn())
    .await?;
    for row in rows {
        let id: Uuid = row.try_get("user_id")?;
        out.insert(
            id,
            Names {
                username: row.try_get("username")?,
                display_name: row.try_get("display_name")?,
            },
        );
    }
    Ok(out)
}

/// `username`: the username alone, `""` when unknown.
pub async fn username(tx: &mut Tx, user: Uuid) -> Result<String, StoreError> {
    Ok(user_names(tx, user).await?.username)
}

/// `requireSameOrgUser`: an unknown id and an id from another org both answer `Forbidden`.
pub async fn require_same_org_user(tx: &mut Tx, org: Uuid, user: Uuid) -> Result<(), StoreError> {
    let found: Option<Uuid> =
        sqlx::query_scalar("SELECT org_id FROM user_projection WHERE user_id = $1")
            .bind(user)
            .fetch_optional(tx.conn())
            .await?;
    match found {
        Some(user_org) if user_org == org => Ok(()),
        _ => Err(StoreError::Forbidden),
    }
}

/// `verifyMembersInOrg`: every DISTINCT id must be a projected user of `org`.
pub async fn verify_members_in_org(
    tx: &mut Tx,
    org: Uuid,
    users: &[Uuid],
) -> Result<(), StoreError> {
    let mut unique: Vec<Uuid> = Vec::with_capacity(users.len());
    for user in users {
        if !unique.contains(user) {
            unique.push(*user);
        }
    }
    if unique.is_empty() {
        return Ok(());
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM user_projection WHERE org_id = $1 AND user_id = ANY($2)",
    )
    .bind(org)
    .bind(&unique)
    .fetch_one(tx.conn())
    .await?;
    if count as usize != unique.len() {
        return Err(StoreError::Forbidden);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_key_is_org_then_user() {
        assert_eq!(user_cache_key("o", "u"), "mc:up:o:u");
    }

    #[test]
    fn cached_name_wire_form_is_u_and_d() {
        let json = serde_json::to_string(&CachedName {
            username: "a".into(),
            display_name: "b".into(),
        })
        .unwrap();
        assert_eq!(json, r#"{"u":"a","d":"b"}"#);
    }
}
