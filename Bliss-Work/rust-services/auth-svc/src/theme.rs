//! Account-wide theme preferences (`service.update_theme_prefs`, `update_custom_theme`; migration 0021).
//!
//! The document `users.theme_prefs` (jsonb) carries the preset, the shared custom palette, whether Custom is active and a
//! `customThemeRevision` counter. Any write advances the SAME counter, which lets a client tell a fresh account-wide change from its
//! own stale in-flight read; a write whose `expectedThemeRevision` differs from the stored revision is a conflict (`Err(())`,
//! the route answers 409 `theme preferences changed; reload and retry`). Not audited (a UI preference). Returns `Ok(Ok(true))` when
//! the document actually changed (the route then emits `user.theme_prefs_changed`).
//!
//! The statements are the legacy ones with `?` rewritten to `jsonb_exists(...)` (the `?` operator is fine for sqlx, this only avoids
//! any placeholder ambiguity) and the JSON handed over as text.
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde_json::Value;

use crate::error::ApiResult;
use crate::pyjson;

const REVISION_OF: &str = "CASE WHEN COALESCE(theme_prefs->>'customThemeRevision', '') ~ '^[0-9]{1,10}$' \
    THEN LEAST((theme_prefs->>'customThemeRevision')::numeric, 2147483647)::int ELSE 0 END";

const NEXT_REVISION: &str = "CASE WHEN COALESCE(theme_prefs->>'customThemeRevision', '') ~ '^[0-9]{1,10}$' \
    THEN LEAST((theme_prefs->>'customThemeRevision')::numeric + 1, 2147483647)::int ELSE 1 END";

async fn current_revision(tx: &mut Tx, user_id: &str) -> ApiResult<Option<i32>> {
    Ok(sqlx::query_scalar::<_, i32>(&format!(
        "SELECT {REVISION_OF} FROM users WHERE id = $1::uuid"
    ))
    .bind(user_id)
    .fetch_optional(tx.conn())
    .await?)
}

/// `update_theme_prefs`. `prefs` holds only the fields the request set (`exclude_unset`).
pub async fn update_theme_prefs(
    tx: &mut Tx,
    user_id: &str,
    prefs: &Value,
    expected_revision: Option<i64>,
) -> ApiResult<Result<bool, ()>> {
    let sql = format!(
        "UPDATE users SET theme_prefs = COALESCE(theme_prefs, '{{}}'::jsonb) || CAST($1 AS jsonb) \
             || jsonb_build_object('customThemeRevision', {NEXT_REVISION}) \
         WHERE id = $2::uuid AND {REVISION_OF} = COALESCE($3::bigint, 0) AND ( \
             (jsonb_exists(CAST($1 AS jsonb), 'theme') \
                AND COALESCE(theme_prefs->'theme', 'null'::jsonb) IS DISTINCT FROM CAST($1 AS jsonb)->'theme') \
             OR (jsonb_exists(CAST($1 AS jsonb), 'customColors') \
                AND COALESCE(theme_prefs->'customColors', 'null'::jsonb) IS DISTINCT FROM CAST($1 AS jsonb)->'customColors') \
             OR (jsonb_exists(CAST($1 AS jsonb), 'customActive') \
                AND COALESCE(theme_prefs->'customActive', 'false'::jsonb) IS DISTINCT FROM CAST($1 AS jsonb)->'customActive'))"
    );
    let result = sqlx::query(&sql)
        .bind(pyjson::dumps_default(prefs))
        .bind(user_id)
        .bind(expected_revision)
        .execute(tx.conn())
        .await?;
    if result.rows_affected() > 0 {
        return Ok(Ok(true));
    }
    let current = current_revision(tx, user_id).await?;
    if i64::from(current.unwrap_or(-1)) != expected_revision.unwrap_or(0) {
        return Ok(Err(()));
    }
    Ok(Ok(false))
}

/// `update_custom_theme`: merge the shared custom palette without touching the device selection fields. `colors = None`
/// stores JSON `null`.
pub async fn update_custom_theme(
    tx: &mut Tx,
    user_id: &str,
    colors: Option<Value>,
    expected_revision: Option<i64>,
) -> ApiResult<Result<bool, ()>> {
    let colors_text = pyjson::dumps_default(&colors.unwrap_or(Value::Null));
    let sql = format!(
        "UPDATE users SET theme_prefs = COALESCE(theme_prefs, \
                jsonb_build_object('theme', 'bluePurple', 'customColors', NULL, 'customActive', false)) \
             || jsonb_build_object('customColors', CAST($1 AS jsonb), 'customThemeRevision', {NEXT_REVISION}) \
         WHERE id = $2::uuid \
           AND ($3::bigint IS NULL OR {REVISION_OF} = $3::bigint) \
           AND COALESCE(theme_prefs->'customColors', 'null'::jsonb) IS DISTINCT FROM CAST($1 AS jsonb)"
    );
    let result = sqlx::query(&sql)
        .bind(&colors_text)
        .bind(user_id)
        .bind(expected_revision)
        .execute(tx.conn())
        .await?;
    if result.rows_affected() > 0 {
        return Ok(Ok(true));
    }
    if let Some(expected) = expected_revision
        && i64::from(current_revision(tx, user_id).await?.unwrap_or(-1)) != expected
    {
        return Ok(Err(()));
    }
    Ok(Ok(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revision_expressions_clamp_to_int_max() {
        assert!(REVISION_OF.contains("2147483647"));
        assert!(NEXT_REVISION.contains("+ 1"));
    }
}
