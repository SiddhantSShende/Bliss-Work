//! Attachments (`internal/store/attachments.go`, `mail_read.go` `GetSentMailAttachment`, `mail_draft.go`
//! `RemoveDraftAttachment`).
//!
//! An attachment belongs to a SCOPE (a DM conversation, a thread, a channel or a mail); anyone who may read the scope may
//! read the file, re-checked on every download so losing access to a channel revokes its files at once. Uploads are
//! content-addressed (`sha256`), created EXPIRING (`expires_at = now() + MEDIA_UPLOAD_TTL`) and committed by the client once
//! the message that references them was accepted (`POST /attachments/{id}/commit`); the server cannot discover references
//! itself because message bodies are encrypted. The filename is stored encrypted (`filename_enc`).
//!
//! The blob and the row are tied together with a per-(org, sha) advisory lock (`attachment-blob:{org}:{sha}`, the Go
//! `hashtextextended` key) so a concurrent removal that unlinks the shared bytes cannot race an upload that dedups onto them
//! (`BlobGone` -> 409).
//!
//! STATUS: written without a compiler; never compiled or executed.

use bliss_db::Tx;
use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::channels::require_channel_member;
use super::dm::conversation_members;
use super::{Store, retry};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::media::BlobStore;

pub const SCOPE_CONVERSATION: &str = "conversation";
pub const SCOPE_THREAD: &str = "thread";
pub const SCOPE_CHANNEL: &str = "channel";
pub const SCOPE_MAIL: &str = "mail";
pub const ROLE_FILE: &str = "file";
pub const ROLE_THUMB: &str = "thumb";
pub const MAX_LINK_BATCH: usize = 50;

pub fn valid_attachment_scope(scope: &str) -> bool {
    matches!(
        scope,
        SCOPE_CONVERSATION | SCOPE_THREAD | SCOPE_CHANNEL | SCOPE_MAIL
    )
}

/// `AttachmentDTO` (`OrgID` is `json:"-"`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct AttachmentDto {
    pub id: String,
    pub scope: String,
    #[serde(rename = "scopeId")]
    pub scope_id: String,
    pub role: String,
    pub sha256: String,
    pub mime: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
    pub filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(rename = "durationMs", skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i32>,
    #[serde(rename = "createdAt")]
    pub created_at: String,
}

pub struct NewAttachment<'a> {
    pub org: Uuid,
    pub uploader: Uuid,
    pub scope: &'a str,
    pub scope_id: Uuid,
    pub role: &'a str,
    pub parent: Option<Uuid>,
    pub sha256: &'a str,
    pub mime: &'a str,
    pub size_bytes: i64,
    pub filename: &'a str,
    pub storage_path: &'a str,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub duration_ms: Option<i32>,
    pub ttl_seconds: i64,
}

/// `requireScopeMember`.
pub(super) async fn require_scope_member(
    tx: &mut Tx,
    org: Uuid,
    scope: &str,
    scope_id: Uuid,
    user: Uuid,
) -> Result<(), StoreError> {
    match scope {
        SCOPE_CONVERSATION => conversation_members(tx, org, scope_id, user)
            .await
            .map(|_| ()),
        SCOPE_THREAD => {
            let member: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM threads t JOIN thread_members tm ON tm.thread_id = t.id AND tm.user_id = $2 \
                  WHERE t.id = $1 AND t.org_id = $3)",
            )
            .bind(scope_id)
            .bind(user)
            .bind(org)
            .fetch_one(tx.conn())
            .await?;
            if member {
                Ok(())
            } else {
                Err(StoreError::Forbidden)
            }
        }
        SCOPE_CHANNEL => require_channel_member(tx, org, scope_id, user).await,
        SCOPE_MAIL => {
            let reader: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM mail_deliveries WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3)",
            )
            .bind(scope_id)
            .bind(user)
            .bind(org)
            .fetch_one(tx.conn())
            .await?;
            if reader {
                Ok(())
            } else {
                Err(StoreError::Forbidden)
            }
        }
        _ => Err(StoreError::Forbidden),
    }
}

/// `attachmentActionBody`: the ONLY text an attachment-activity message may carry (authored from the sender's projected name
/// and the attachment row's filename, never from client text).
pub fn attachment_action_body(
    opened: bool,
    display: &str,
    username: &str,
    filename: &str,
) -> String {
    let name = if !display.is_empty() {
        display
    } else if !username.is_empty() {
        username
    } else {
        "Someone"
    };
    format!(
        "{name} {} {filename}",
        if opened { "opened" } else { "downloaded" }
    )
}

async fn filename_of(
    store: &Store,
    tx: &mut Tx,
    org: Uuid,
    row: &sqlx::postgres::PgRow,
) -> Result<String, StoreError> {
    let enc: Option<Vec<u8>> = row.try_get("filename_enc")?;
    let plain: Option<String> = row.try_get("filename")?;
    Ok(
        crypto_boundary::decrypt_column(
            &store.cryptor,
            tx,
            &org.to_string(),
            enc.as_deref(),
            plain,
        )
        .await?,
    )
}

impl Store {
    /// `AuthorizeAttachmentScope`.
    pub async fn authorize_attachment_scope(
        &self,
        org: Uuid,
        user: Uuid,
        scope: &str,
        scope_id: Uuid,
    ) -> Result<(), StoreError> {
        if !valid_attachment_scope(scope) {
            return Err(StoreError::Forbidden);
        }
        let mut tx = self.begin_org(org).await?;
        require_scope_member(&mut tx, org, scope, scope_id, user).await?;
        tx.commit().await?;
        Ok(())
    }

    /// `OrgMediaBytesLast24h`: the rolling per-org upload quota input.
    pub async fn org_media_bytes_last_24h(&self, org: Uuid) -> Result<i64, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let total: i64 = sqlx::query_scalar(
            "SELECT COALESCE(sum(size_bytes), 0)::bigint FROM attachments WHERE org_id = $1 AND created_at > now() - interval '24 hours'",
        )
        .bind(org)
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(total)
    }

    /// `CreateAttachment`: membership, parent (a thumbnail's file must be the uploader's own in the SAME scope), the
    /// blob-present check under the blob lock, then the expiring row.
    pub async fn create_attachment(
        &self,
        input: &NewAttachment<'_>,
        blobs: &BlobStore,
    ) -> Result<AttachmentDto, StoreError> {
        if !valid_attachment_scope(input.scope)
            || (input.role != ROLE_FILE && input.role != ROLE_THUMB)
        {
            return Err(StoreError::Forbidden);
        }
        let id = Uuid::now_v7();
        let mut tx = self.begin_org(input.org).await?;
        require_scope_member(
            &mut tx,
            input.org,
            input.scope,
            input.scope_id,
            input.uploader,
        )
        .await?;
        if let Some(parent) = input.parent {
            let row = sqlx::query("SELECT scope, scope_id, uploader_id FROM attachments WHERE id = $1 AND org_id = $2")
                .bind(parent)
                .bind(input.org)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else {
                return Err(StoreError::Forbidden);
            };
            let (scope, scope_id, uploader): (String, Uuid, Uuid) = (
                row.try_get("scope")?,
                row.try_get("scope_id")?,
                row.try_get("uploader_id")?,
            );
            if scope != input.scope || scope_id != input.scope_id || uploader != input.uploader {
                return Err(StoreError::Forbidden);
            }
        }
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("attachment-blob:{}:{}", input.org, input.sha256))
            .execute(tx.conn())
            .await?;
        if !blobs.exists(input.org, input.sha256).await {
            return Err(StoreError::BlobGone);
        }
        let name_enc = crypto_boundary::encrypt(
            &self.cryptor,
            &mut tx,
            &input.org.to_string(),
            input.filename,
        )
        .await?;
        let created: String = sqlx::query_scalar(
            "INSERT INTO attachments (id, org_id, uploader_id, scope, scope_id, role, parent_attachment_id, sha256, mime, size_bytes, \
                filename, filename_enc, width, height, duration_ms, storage_path, expires_at) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,NULL,$11,$12,$13,$14,$15, now() + $16::text::interval) \
             RETURNING to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
        )
        .bind(id)
        .bind(input.org)
        .bind(input.uploader)
        .bind(input.scope)
        .bind(input.scope_id)
        .bind(input.role)
        .bind(input.parent)
        .bind(input.sha256)
        .bind(input.mime)
        .bind(input.size_bytes)
        .bind(&name_enc)
        .bind(input.width)
        .bind(input.height)
        .bind(input.duration_ms)
        .bind(input.storage_path)
        .bind(format!("{} seconds", input.ttl_seconds))
        .fetch_one(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(AttachmentDto {
            id: id.to_string(),
            scope: input.scope.to_owned(),
            scope_id: input.scope_id.to_string(),
            role: input.role.to_owned(),
            sha256: input.sha256.to_owned(),
            mime: input.mime.to_owned(),
            size_bytes: input.size_bytes,
            filename: input.filename.to_owned(),
            width: input.width,
            height: input.height,
            duration_ms: input.duration_ms,
            created_at: created,
        })
    }

    /// `CommitAttachment`: only the uploader; also commits its thumbnails.
    pub async fn commit_attachment(
        &self,
        org: Uuid,
        user: Uuid,
        id: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let uploader: Option<Uuid> =
            sqlx::query_scalar("SELECT uploader_id FROM attachments WHERE id = $1 AND org_id = $2")
                .bind(id)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
        match uploader {
            None => return Err(StoreError::NotFound),
            Some(uploader) if uploader != user => return Err(StoreError::Forbidden),
            Some(_) => {}
        }
        sqlx::query("UPDATE attachments SET expires_at = NULL WHERE org_id = $1 AND (id = $2 OR parent_attachment_id = $2)")
            .bind(org)
            .bind(id)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `AuthorizeAttachmentReads`: the subset of `ids` the caller may read, in request order; each distinct scope is checked
    /// once. Unknown and forbidden ids are silently absent (no oracle).
    pub async fn authorize_attachment_reads(
        &self,
        org: Uuid,
        user: Uuid,
        ids: &[Uuid],
    ) -> Result<Vec<Uuid>, StoreError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_org(org).await?;
        let rows = sqlx::query("SELECT id, scope, scope_id FROM attachments WHERE org_id = $1 AND id = ANY($2::uuid[])")
            .bind(org)
            .bind(ids)
            .fetch_all(tx.conn())
            .await?;
        let mut verdicts: Vec<(String, Uuid, bool)> = Vec::new();
        let mut allowed_ids: Vec<Uuid> = Vec::new();
        for row in &rows {
            let (id, scope, scope_id): (Uuid, String, Uuid) = (
                row.try_get("id")?,
                row.try_get("scope")?,
                row.try_get("scope_id")?,
            );
            let verdict = match verdicts
                .iter()
                .find(|(s, sid, _)| *s == scope && *sid == scope_id)
            {
                Some((_, _, verdict)) => *verdict,
                None => {
                    let verdict =
                        match require_scope_member(&mut tx, org, &scope, scope_id, user).await {
                            Ok(()) => true,
                            Err(StoreError::Forbidden) => false,
                            Err(other) => return Err(other),
                        };
                    verdicts.push((scope, scope_id, verdict));
                    verdict
                }
            };
            if verdict {
                allowed_ids.push(id);
            }
        }
        tx.commit().await?;
        Ok(ids
            .iter()
            .filter(|id| allowed_ids.contains(id))
            .copied()
            .collect())
    }

    /// `GetAttachmentForDownload`: the row plus a fresh scope-membership check as the granted user.
    pub async fn get_attachment_for_download(
        &self,
        org: Uuid,
        user: Uuid,
        id: Uuid,
    ) -> Result<AttachmentDto, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let row = sqlx::query(
            "SELECT id, scope, scope_id, role, sha256, mime, size_bytes, filename, filename_enc, width, height, duration_ms, \
                    to_char(created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS created \
               FROM attachments WHERE id = $1 AND org_id = $2",
        )
        .bind(id)
        .bind(org)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let scope: String = row.try_get("scope")?;
        let scope_id: Uuid = row.try_get("scope_id")?;
        require_scope_member(&mut tx, org, &scope, scope_id, user).await?;
        let filename = filename_of(self, &mut tx, org, &row).await?;
        let dto = AttachmentDto {
            id: row.try_get::<Uuid, _>("id")?.to_string(),
            scope,
            scope_id: scope_id.to_string(),
            role: row.try_get("role")?,
            sha256: row.try_get("sha256")?,
            mime: row.try_get("mime")?,
            size_bytes: row.try_get("size_bytes")?,
            filename,
            width: row.try_get("width")?,
            height: row.try_get("height")?,
            duration_ms: row.try_get("duration_ms")?,
            created_at: row.try_get("created")?,
        };
        tx.commit().await?;
        Ok(dto)
    }

    /// `attachmentForActivity`: the filename for an "X opened/downloaded Y" notice; the attachment must live in THIS scope.
    pub(super) async fn attachment_for_activity(
        &self,
        tx: &mut Tx,
        org: Uuid,
        attachment: Uuid,
        user: Uuid,
        want_scope: &str,
        want_scope_id: Uuid,
    ) -> Result<String, StoreError> {
        let row = sqlx::query("SELECT scope, scope_id, filename, filename_enc FROM attachments WHERE id = $1 AND org_id = $2")
            .bind(attachment)
            .bind(org)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let (scope, scope_id): (String, Uuid) = (row.try_get("scope")?, row.try_get("scope_id")?);
        if scope != want_scope || scope_id != want_scope_id {
            return Err(StoreError::NotFound);
        }
        require_scope_member(tx, org, &scope, scope_id, user).await?;
        let enc: Option<Vec<u8>> = row.try_get("filename_enc")?;
        let plain: Option<String> = row.try_get("filename")?;
        if enc.is_none() && plain.is_none() {
            return Err(StoreError::NotFound);
        }
        Ok(crypto_boundary::decrypt_column(
            &self.cryptor,
            tx,
            &org.to_string(),
            enc.as_deref(),
            plain,
        )
        .await?)
    }

    /// `GetSentMailAttachment` (`GET /internal/mail/{mailId}/attachments/{id}` for email-worker): only files of a SENT mail.
    pub async fn get_sent_mail_attachment(
        &self,
        org: Uuid,
        mail: Uuid,
        attachment: Uuid,
    ) -> Result<(String, String, i64, String), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let row = sqlx::query(
            "SELECT a.sha256, a.mime, a.size_bytes, a.filename, a.filename_enc FROM attachments a \
               JOIN mail_messages m ON m.id = a.scope_id AND m.org_id = a.org_id AND m.status = 'SENT' \
              WHERE a.id = $1 AND a.org_id = $2 AND a.scope = 'mail' AND a.scope_id = $3 AND a.role = 'file'",
        )
        .bind(attachment)
        .bind(org)
        .bind(mail)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let filename = filename_of(self, &mut tx, org, &row).await?;
        let out = (
            row.try_get("sha256")?,
            row.try_get("mime")?,
            row.try_get("size_bytes")?,
            filename,
        );
        tx.commit().await?;
        Ok(out)
    }

    /// `ReapExpiredAttachments` (`cmd/gc-attachments`): delete up to `limit` expired, never-committed rows and return the
    /// `(org, sha256)` of blobs no SURVIVING row references. The exclusion list is the read-only `doomed` CTE, not a scan of
    /// `attachments`: every sub-statement of a data-modifying `WITH` sees the same pre-DELETE snapshot, so a plain scan would
    /// always find each doomed row's own about-to-be-deleted self as a "sibling" and the result would always be empty.
    pub async fn reap_expired_attachments(
        &self,
        limit: i64,
    ) -> Result<Vec<(Uuid, String)>, StoreError> {
        let limit = if limit <= 0 { 500 } else { limit };
        let mut tx = self.begin_bypass().await?;
        let rows = sqlx::query(
            "WITH doomed AS (SELECT id FROM attachments WHERE expires_at IS NOT NULL AND expires_at < now() ORDER BY expires_at LIMIT $1), \
                  gone AS (DELETE FROM attachments a USING doomed d WHERE a.id = d.id RETURNING a.org_id, a.sha256) \
             SELECT g.org_id, g.sha256 FROM gone g \
              WHERE NOT EXISTS (SELECT 1 FROM attachments k WHERE k.org_id = g.org_id AND k.sha256 = g.sha256 \
                                   AND k.id NOT IN (SELECT id FROM doomed))",
        )
        .bind(limit)
        .fetch_all(tx.conn())
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push((
                row.try_get::<Uuid, _>("org_id")?,
                row.try_get::<String, _>("sha256")?,
            ));
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `CountExpiredAttachments` (the `GC_DRY_RUN` report): rows and an upper bound of reclaimable bytes.
    pub async fn count_expired_attachments(&self) -> Result<(i64, i64), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let row = sqlx::query("SELECT count(*) AS rows, COALESCE(sum(size_bytes), 0)::bigint AS bytes FROM attachments WHERE expires_at IS NOT NULL AND expires_at < now()")
            .fetch_one(tx.conn())
            .await?;
        let out = (row.try_get("rows")?, row.try_get("bytes")?);
        tx.commit().await?;
        Ok(out)
    }

    /// `RemoveDraftAttachment`: delete a draft attachment (and its thumbnails); returns the hash when NO other attachment of
    /// the org still references the bytes, so the caller can unlink the blob.
    pub async fn remove_draft_attachment(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
        attachment: Uuid,
    ) -> Result<Option<String>, StoreError> {
        retry(|| async move {
            let mut tx = self.begin_org(org).await?;
            let row = sqlx::query("SELECT author_user_id, status FROM mail_messages WHERE id = $1 AND org_id = $2 FOR UPDATE")
                .bind(mail)
                .bind(org)
                .fetch_optional(tx.conn())
                .await?;
            let Some(row) = row else { return Err(StoreError::NotFound) };
            let author: Option<Uuid> = row.try_get("author_user_id")?;
            let status: String = row.try_get("status")?;
            if author != Some(user) {
                return Err(StoreError::Forbidden);
            }
            if status != "DRAFT" {
                return Err(StoreError::MailAlreadySent);
            }
            let sha: Option<String> = sqlx::query_scalar(
                "WITH gone AS (DELETE FROM attachments WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2 \
                                  AND (id = $3 OR parent_attachment_id = $3) RETURNING sha256, role) \
                 SELECT sha256 FROM gone WHERE role = 'file'",
            )
            .bind(org)
            .bind(mail)
            .bind(attachment)
            .fetch_optional(tx.conn())
            .await?;
            let Some(sha) = sha else { return Err(StoreError::NotFound) };
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("attachment-blob:{org}:{sha}"))
                .execute(tx.conn())
                .await?;
            let still: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM attachments WHERE org_id = $1 AND sha256 = $2)")
                .bind(org)
                .bind(&sha)
                .fetch_one(tx.conn())
                .await?;
            tx.commit().await?;
            Ok((!still).then_some(sha))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scopes_and_action_bodies() {
        assert!(valid_attachment_scope("mail") && valid_attachment_scope("thread"));
        assert!(!valid_attachment_scope("org"));
        assert_eq!(
            attachment_action_body(true, "", "", "a.pdf"),
            "Someone opened a.pdf"
        );
        assert_eq!(
            attachment_action_body(false, "Ann", "ann", "a.pdf"),
            "Ann downloaded a.pdf"
        );
    }

    #[test]
    fn attachment_json_omits_absent_dimensions() {
        let dto = AttachmentDto {
            id: "i".into(),
            scope: "channel".into(),
            scope_id: "s".into(),
            role: "file".into(),
            sha256: "h".into(),
            mime: "image/png".into(),
            size_bytes: 3,
            filename: "a.png".into(),
            width: Some(10),
            height: None,
            duration_ms: None,
            created_at: "t".into(),
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"id":"i","scope":"channel","scopeId":"s","role":"file","sha256":"h","mime":"image/png","sizeBytes":3,"filename":"a.png","width":10,"createdAt":"t"}"#
        );
    }
}
