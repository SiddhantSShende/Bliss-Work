//! Transaction bodies for member administration (`routes/members_service.py`): role change, suspend/reactivate/remove, leave.
//!
//! Every function assumes the caller scoped the transaction to the org (`dbx::begin_org*`); the sole exception is [`leave_org_tx`],
//! which is cross-org by nature and expects the bypass scope. Invariants enforced here (they need to hold across the read-then-write
//! window): an org is never left with zero active admins (advisory lock `org_admins:<org>`, taken BEFORE the audit lock); the caller
//! is an active `org_admin` NOW with a live session (database, not the 300 s token); nobody changes the Owner's role or standing
//! (`rbac`; migration 0027 makes the database refuse it too); an identity never gives up its last membership (advisory lock
//! `identity:<id>` before the org lock).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::{BTreeSet, HashMap};

use bliss_db::Tx;
use serde::Serialize;
use serde_json::{Value, json};
use sqlx::Row;

use crate::audit::{context_meta, write_audit};
use crate::billing::{self, Policy};
use crate::dbx;
use crate::error::{ApiErr, ApiResult};
use crate::events::{TOPIC_AUTH, build_event, enqueue_event};
use crate::rbac::{self, OWNER_REQUIRED, OWNER_TRANSFER_REQUIRED, TRANSFER_PATH};
use crate::security::{Principal, RequestCtx};
use crate::service;
use crate::state::AppState;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MemberDto {
    pub id: String,
    pub username: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
    pub email: String,
    pub roles: Vec<String>,
    pub status: String,
    #[serde(rename = "emailVerified")]
    pub email_verified: bool,
    #[serde(rename = "createdAt")]
    pub created_at: String,
    #[serde(rename = "removedAt")]
    pub removed_at: Option<String>,
    #[serde(rename = "avatarUrl")]
    pub avatar_url: Option<String>,
    #[serde(rename = "isOwner")]
    pub is_owner: bool,
    #[serde(rename = "mfaEnrolled")]
    pub mfa_enrolled: bool,
}

pub async fn lock_org_admins(tx: &mut Tx, org_id: &str) -> ApiResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("org_admins:{org_id}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

pub async fn lock_identity(tx: &mut Tx, identity_id: &str) -> ApiResult<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1)::bigint)")
        .bind(format!("identity:{identity_id}"))
        .execute(tx.conn())
        .await?;
    Ok(())
}

/// `would_orphan_org`: true when acting on `target_id` would leave zero admins.
pub fn would_orphan_org(active_admin_ids: &BTreeSet<String>, target_id: &str) -> bool {
    !active_admin_ids.iter().any(|id| id != target_id)
}

pub async fn active_admin_ids(tx: &mut Tx, org_id: &str) -> ApiResult<BTreeSet<String>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT u.id::text FROM users u JOIN user_roles ur ON ur.user_id = u.id JOIN roles r ON r.id = ur.role_id \
         WHERE u.org_id = $1::uuid AND u.status = 'active' AND r.name = 'org_admin'",
    )
    .bind(org_id)
    .fetch_all(tx.conn())
    .await?;
    Ok(rows.into_iter().collect())
}

struct Live {
    status: String,
    org_deleted: bool,
    is_admin: bool,
    session_live: bool,
}

async fn live_state(tx: &mut Tx, principal: &Principal) -> ApiResult<Option<Live>> {
    let sid = match &principal.sid {
        Some(sid) => Some(
            uuid::Uuid::parse_str(sid)
                .map_err(|_| rbac::insufficient_role("session is no longer valid"))?
                .hyphenated()
                .to_string(),
        ),
        None => None,
    };
    let row = sqlx::query(
        "SELECT u.status, o.deleted_at IS NOT NULL AS org_deleted, \
                EXISTS (SELECT 1 FROM user_roles ur JOIN roles r ON r.id = ur.role_id WHERE ur.user_id = u.id AND r.name = 'org_admin') AS is_admin, \
                ($3::uuid IS NULL OR EXISTS (SELECT 1 FROM refresh_tokens t WHERE t.family_id = $3::uuid AND t.user_id = u.id AND NOT t.revoked AND t.expires_at > now())) AS session_live \
           FROM users u JOIN orgs o ON o.id = u.org_id WHERE u.id = $1::uuid AND u.org_id = $2::uuid",
    )
    .bind(&principal.user_id)
    .bind(&principal.org_id)
    .bind(sid)
    .fetch_optional(tx.conn())
    .await?;
    row.map(|r| {
        Ok(Live {
            status: r.try_get("status")?,
            org_deleted: r.try_get("org_deleted")?,
            is_admin: r.try_get("is_admin")?,
            session_live: r.try_get("session_live")?,
        })
    })
    .transpose()
    .map_err(|e: sqlx::Error| ApiErr::from(e))
}

/// The caller is an active member of the token's org with a live session (not necessarily an admin).
pub async fn require_live_member(tx: &mut Tx, principal: &Principal) -> ApiResult<()> {
    match live_state(tx, principal).await? {
        Some(l) if !l.org_deleted && l.status == "active" => {
            if l.session_live {
                Ok(())
            } else {
                Err(rbac::insufficient_role("session is no longer valid"))
            }
        }
        _ => Err(rbac::insufficient_role(
            "account is not active in this organization",
        )),
    }
}

/// Re-verify the caller against the DATABASE: row in the token's org, active, org not deleted, still `org_admin`, session live.
pub async fn require_live_admin(tx: &mut Tx, principal: &Principal) -> ApiResult<()> {
    match live_state(tx, principal).await? {
        Some(l) if !l.org_deleted && l.status == "active" && l.is_admin => {
            if l.session_live {
                Ok(())
            } else {
                Err(rbac::insufficient_role("session is no longer valid"))
            }
        }
        _ => Err(rbac::insufficient_role("org_admin role required")),
    }
}

/// The org's Owner from the database (`None` for an org with no owner on record, migration 0026).
pub async fn get_owner_id(tx: &mut Tx, org_id: &str) -> ApiResult<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT owner_user_id::text FROM orgs WHERE id = $1::uuid",
    )
    .bind(org_id)
    .fetch_optional(tx.conn())
    .await?
    .flatten())
}

/// The caller must be the org's Owner per the database, right now. `lock` takes the org-admins lock first.
pub async fn require_live_owner(tx: &mut Tx, principal: &Principal, lock: bool) -> ApiResult<()> {
    if lock {
        lock_org_admins(tx, &principal.org_id).await?;
    }
    require_live_admin(tx, principal).await?;
    match get_owner_id(tx, &principal.org_id).await? {
        None => Err(rbac::rbac_error(
            403,
            OWNER_REQUIRED,
            "this organization has no owner on record; an owner must be assigned first",
            None,
        )),
        Some(owner) if owner != principal.user_id => Err(rbac::rbac_error(
            403,
            OWNER_REQUIRED,
            "only the organization owner can do this",
            None,
        )),
        Some(_) => Ok(()),
    }
}

pub async fn load_member(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
) -> ApiResult<MemberDto> {
    let sql = format!(
        "SELECT status, email_verified, {} AS created_at, {} AS removed_at, (mfa_enrolled AND mfa_totp_secret_enc IS NOT NULL) AS mfa_verified \
           FROM users WHERE id = $1::uuid AND org_id = $2::uuid",
        dbx::iso_z("created_at"),
        dbx::iso_z("removed_at")
    );
    let row = sqlx::query(&sql)
        .bind(user_id)
        .bind(org_id)
        .fetch_optional(tx.conn())
        .await?;
    let not_found = || ApiErr::not_found("member not found");
    let row = row.ok_or_else(not_found)?;
    let dto = service::user_dto(state, tx, user_id, false)
        .await?
        .ok_or_else(not_found)?;
    let owner = get_owner_id(tx, org_id).await?;
    Ok(MemberDto {
        id: dto.id,
        username: dto.username,
        display_name: dto.display_name,
        email: dto.email,
        roles: dto.roles,
        status: row.try_get("status")?,
        email_verified: row
            .try_get::<Option<bool>, _>("email_verified")?
            .unwrap_or(false),
        created_at: row.try_get("created_at")?,
        removed_at: row.try_get("removed_at")?,
        avatar_url: dto.avatar_url,
        is_owner: owner.as_deref() == Some(user_id),
        mfa_enrolled: row
            .try_get::<Option<bool>, _>("mfa_verified")?
            .unwrap_or(false),
    })
}

/// `load_members_for_org`: every membership, active first then alphabetical, in two queries.
pub async fn load_members_for_org(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    limit: Option<i64>,
) -> ApiResult<Vec<MemberDto>> {
    let sql = format!(
        "SELECT id::text AS id, username, status, email_verified, {} AS created_at, {} AS removed_at, display_name_enc, email_enc, avatar_enc, \
                (mfa_enrolled AND mfa_totp_secret_enc IS NOT NULL) AS mfa_verified, (SELECT owner_user_id::text FROM orgs WHERE id = $1::uuid) AS owner_id \
           FROM users WHERE org_id = $1::uuid ORDER BY (status = 'active') DESC, username LIMIT $2",
        dbx::iso_z("created_at"),
        dbx::iso_z("removed_at")
    );
    let rows = sqlx::query(&sql)
        .bind(org_id)
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = rows
        .iter()
        .map(|r| r.try_get::<String, _>("id"))
        .collect::<Result<_, _>>()?;
    let mut roles: HashMap<String, Vec<String>> = service::roles_by_user_id(tx, &ids).await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        let id: String = row.try_get("id")?;
        let dn: Option<Vec<u8>> = row.try_get("display_name_enc")?;
        let em: Option<Vec<u8>> = row.try_get("email_enc")?;
        let av: Option<Vec<u8>> = row.try_get("avatar_enc")?;
        let owner: Option<String> = row.try_get("owner_id")?;
        out.push(MemberDto {
            display_name: state
                .cryptor
                .decrypt(tx, org_id, dn.as_deref())
                .await?
                .unwrap_or_default(),
            email: state
                .cryptor
                .decrypt(tx, org_id, em.as_deref())
                .await?
                .unwrap_or_default(),
            avatar_url: state
                .cryptor
                .decrypt(tx, org_id, av.as_deref())
                .await?
                .filter(|a| !a.is_empty()),
            roles: roles.remove(&id).unwrap_or_default(),
            username: row.try_get("username")?,
            status: row.try_get("status")?,
            email_verified: row
                .try_get::<Option<bool>, _>("email_verified")?
                .unwrap_or(false),
            created_at: row.try_get("created_at")?,
            removed_at: row.try_get("removed_at")?,
            is_owner: owner.as_deref() == Some(id.as_str()),
            mfa_enrolled: row
                .try_get::<Option<bool>, _>("mfa_verified")?
                .unwrap_or(false),
            id,
        });
    }
    Ok(out)
}

/// `_emit`: `auth.events` from the same transaction (`actorId` always present).
pub async fn emit(
    tx: &mut Tx,
    org_id: &str,
    actor_id: &str,
    event_type: &str,
    user_id: &str,
    extra: Vec<(&str, Value)>,
) -> ApiResult<()> {
    let mut payload = vec![("userId", json!(user_id)), ("actorId", json!(actor_id))];
    payload.extend(extra);
    enqueue_event(
        tx,
        TOPIC_AUTH,
        user_id,
        &build_event(event_type, org_id, payload),
    )
    .await?;
    Ok(())
}

fn ctx_meta(ctx: &RequestCtx, extra: Vec<(&str, Value)>) -> Value {
    context_meta(
        None,
        ctx.ip.as_deref(),
        ctx.user_agent.as_deref(),
        ctx.request_id.as_deref(),
        extra,
    )
}

fn policy(state: &AppState) -> Policy {
    Policy::from_settings(&state.settings)
}

pub async fn change_role_tx(
    state: &AppState,
    tx: &mut Tx,
    principal: &Principal,
    user_id: &str,
    role: &str,
    ctx: &RequestCtx,
) -> ApiResult<MemberDto> {
    lock_org_admins(tx, &principal.org_id).await?;
    require_live_admin(tx, principal).await?;
    let owner = get_owner_id(tx, &principal.org_id).await?;
    rbac::assert_member_mutation_allowed(&principal.user_id, user_id, owner.as_deref())?;
    let member = load_member(state, tx, &principal.org_id, user_id).await?;
    let owner = get_owner_id(tx, &principal.org_id).await?;
    rbac::assert_admin_governance(
        &principal.user_id,
        owner.as_deref(),
        member.roles.iter().any(|r| r == "org_admin"),
        role == "org_admin",
    )?;
    if member.status != "active" {
        return Err(ApiErr::conflict(
            "reactivate this member before changing their role",
        ));
    }
    let current: BTreeSet<String> = member.roles.iter().cloned().collect();
    if current.contains(role) && current.len() == 1 {
        return Ok(member);
    }
    if role != "org_admin" {
        let admins = active_admin_ids(tx, &principal.org_id).await?;
        if would_orphan_org(&admins, user_id) {
            return Err(ApiErr::conflict(
                "this is the last admin \u{2014} promote someone else first",
            ));
        }
    }
    let rid = service::role_id(tx, role).await?;
    sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
        .bind(user_id)
        .execute(tx.conn())
        .await?;
    sqlx::query(
        "INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1::uuid, $2, $3::uuid)",
    )
    .bind(user_id)
    .bind(rid)
    .bind(&principal.org_id)
    .execute(tx.conn())
    .await?;
    service::revoke_all_user_tokens(tx, user_id).await?;
    emit(
        tx,
        &principal.org_id,
        &principal.user_id,
        "user.role_changed",
        user_id,
        vec![("roles", json!([role]))],
    )
    .await?;
    let meta = ctx_meta(
        ctx,
        vec![
            ("from", json!(current.iter().collect::<Vec<_>>())),
            ("to", json!(role)),
        ],
    );
    write_audit(
        tx,
        &principal.org_id,
        Some(&principal.user_id),
        "member.role_changed",
        Some(user_id),
        Some(&meta),
    )
    .await?;
    load_member(state, tx, &principal.org_id, user_id).await
}

/// `_apply_status`: flip `users.status` and the side effects the new value implies (seat accounting included).
pub async fn apply_status(
    state: &AppState,
    tx: &mut Tx,
    org_id: &str,
    user_id: &str,
    new_status: &str,
) -> ApiResult<()> {
    let policy = policy(state);
    if new_status == "active" {
        billing::reserve_seat(tx, org_id, &policy, 1, None).await?;
    }
    sqlx::query("UPDATE users SET status = $1, removed_at = CASE WHEN $1 = 'removed' THEN now() ELSE NULL END WHERE id = $2::uuid AND org_id = $3::uuid")
        .bind(new_status)
        .bind(user_id)
        .bind(org_id)
        .execute(tx.conn())
        .await?;
    if new_status == "removed" {
        sqlx::query("DELETE FROM user_roles WHERE user_id = $1::uuid")
            .bind(user_id)
            .execute(tx.conn())
            .await?;
        sqlx::query("UPDATE identities SET last_user_id = NULL WHERE last_user_id = $1::uuid")
            .bind(user_id)
            .execute(tx.conn())
            .await?;
    }
    if new_status == "active" {
        if service::roles_for_user(tx, user_id).await?.is_empty() {
            let rid = service::role_id(tx, "member").await?;
            sqlx::query(
                "INSERT INTO user_roles (user_id, role_id, org_id) VALUES ($1::uuid, $2, $3::uuid)",
            )
            .bind(user_id)
            .bind(rid)
            .bind(org_id)
            .execute(tx.conn())
            .await?;
        }
    } else {
        service::revoke_all_user_tokens(tx, user_id).await?;
        billing::refresh_over_limit(tx, org_id, &policy).await?;
    }
    Ok(())
}

pub async fn set_status_tx(
    state: &AppState,
    tx: &mut Tx,
    principal: &Principal,
    user_id: &str,
    new_status: &str,
    ctx: &RequestCtx,
) -> ApiResult<MemberDto> {
    lock_org_admins(tx, &principal.org_id).await?;
    require_live_admin(tx, principal).await?;
    let owner = get_owner_id(tx, &principal.org_id).await?;
    rbac::assert_member_mutation_allowed(&principal.user_id, user_id, owner.as_deref())?;
    let member = load_member(state, tx, &principal.org_id, user_id).await?;
    let owner = get_owner_id(tx, &principal.org_id).await?;
    rbac::assert_admin_governance(
        &principal.user_id,
        owner.as_deref(),
        member.roles.iter().any(|r| r == "org_admin"),
        false,
    )?;
    if member.status == new_status {
        return Ok(member);
    }
    if new_status != "active" {
        let admins = active_admin_ids(tx, &principal.org_id).await?;
        if would_orphan_org(&admins, user_id) {
            return Err(ApiErr::conflict(
                "this is the last admin \u{2014} promote someone else first",
            ));
        }
    }
    apply_status(state, tx, &principal.org_id, user_id, new_status).await?;
    let (event, action) = match new_status {
        "suspended" => ("user.deactivated", "member.deactivated"),
        "removed" => ("user.removed", "member.removed"),
        _ => ("user.reactivated", "member.reactivated"),
    };
    emit(
        tx,
        &principal.org_id,
        &principal.user_id,
        event,
        user_id,
        vec![],
    )
    .await?;
    let meta = ctx_meta(
        ctx,
        vec![("from", json!(member.status)), ("to", json!(new_status))],
    );
    write_audit(
        tx,
        &principal.org_id,
        Some(&principal.user_id),
        action,
        Some(user_id),
        Some(&meta),
    )
    .await?;
    note_if_orphaned(tx, &principal.org_id, &principal.user_id).await?;
    load_member(state, tx, &principal.org_id, user_id).await
}

/// `leave_org_tx`: give up the caller's OWN membership in `org_id`; returns the `users` row id left. Expects the bypass scope.
pub async fn leave_org_tx(
    state: &AppState,
    tx: &mut Tx,
    identity_id: &str,
    org_id: &str,
    ctx: &RequestCtx,
) -> ApiResult<String> {
    lock_identity(tx, identity_id).await?;
    lock_org_admins(tx, org_id).await?;
    let memberships = service::memberships_for_identity(tx, identity_id).await?;
    let Some(leaving) = memberships.iter().find(|m| m.org_id == org_id) else {
        return Err(ApiErr::not_found("not a member of that organization"));
    };
    if memberships.len() == 1 {
        return Err(ApiErr::conflict(
            "this is your only organization \u{2014} you cannot leave it",
        ));
    }
    let user_id = leaving.user_id.clone();
    if get_owner_id(tx, org_id).await?.as_deref() == Some(user_id.as_str()) {
        let mut extra = serde_json::Map::new();
        extra.insert("transferPath".into(), json!(TRANSFER_PATH));
        return Err(rbac::rbac_error(
            409,
            OWNER_TRANSFER_REQUIRED,
            "you own this organization \u{2014} transfer ownership to another member before leaving",
            Some(extra),
        ));
    }
    let admins = active_admin_ids(tx, org_id).await?;
    if would_orphan_org(&admins, &user_id) {
        return Err(ApiErr::conflict(
            "you are the last admin \u{2014} promote someone else before leaving",
        ));
    }
    apply_status(state, tx, org_id, &user_id, "removed").await?;
    emit(tx, org_id, &user_id, "user.removed", &user_id, vec![]).await?;
    let meta = ctx_meta(
        ctx,
        vec![("from", json!("active")), ("to", json!("removed"))],
    );
    write_audit(
        tx,
        org_id,
        Some(&user_id),
        "member.left",
        Some(&user_id),
        Some(&meta),
    )
    .await?;
    note_if_orphaned(tx, org_id, &user_id).await?;
    Ok(user_id)
}

/// A DETECTOR, not an actor: record that an org has no active members left.
pub async fn note_if_orphaned(tx: &mut Tx, org_id: &str, actor_id: &str) -> ApiResult<()> {
    let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM users WHERE org_id = $1::uuid AND status = 'active'",
    )
    .bind(org_id)
    .fetch_one(tx.conn())
    .await?;
    if remaining > 0 {
        return Ok(());
    }
    write_audit(
        tx,
        org_id,
        Some(actor_id),
        "org.orphaned",
        Some(org_id),
        Some(&json!({"activeMembers": 0})),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphan_check_is_subtraction_not_count() {
        let admins: BTreeSet<String> = ["a".to_owned()].into_iter().collect();
        assert!(
            would_orphan_org(&admins, "a"),
            "demoting the only admin always orphans"
        );
        assert!(
            !would_orphan_org(&admins, "m"),
            "demoting a plain member never does"
        );
        let two: BTreeSet<String> = ["a".to_owned(), "b".to_owned()].into_iter().collect();
        assert!(!would_orphan_org(&two, "a"));
        assert!(would_orphan_org(&BTreeSet::new(), "x"));
    }

    #[test]
    fn member_dto_json_keys() {
        let m = MemberDto {
            id: "1".into(),
            username: "u".into(),
            display_name: "d".into(),
            email: "e".into(),
            roles: vec![],
            status: "active".into(),
            email_verified: true,
            created_at: "c".into(),
            removed_at: None,
            avatar_url: None,
            is_owner: false,
            mfa_enrolled: false,
        };
        let v = serde_json::to_value(&m).expect("json");
        let keys: Vec<&str> = v
            .as_object()
            .expect("obj")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "username",
                "displayName",
                "email",
                "roles",
                "status",
                "emailVerified",
                "createdAt",
                "removedAt",
                "avatarUrl",
                "isOwner",
                "mfaEnrolled"
            ]
        );
    }
}
