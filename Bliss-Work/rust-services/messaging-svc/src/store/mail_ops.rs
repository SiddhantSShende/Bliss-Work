//! The mail feature proper: ports of `mail.go` (drafts, address rules), `mail_draft.go` (`SaveMailDraft`, `ListMailDrafts`),
//! `mail_send.go` (`SendMail`, `SetMailExternalRef`), `mail_deliver.go` (`deliverMailInApp`, `deliverMailToOwners`,
//! `queueMailOutbound`), `mail_inbound.go` (`DeliverInboundMail`), `mail_read.go` (`GetMail`, `MarkMailRead`,
//! `SetMailReadForOwner`), `mail_attachment_download.go` (`RecordMailAttachmentDownload`) and `inbox.go`
//! (`HideMailForOwner`).
//!
//! A sent mail fans out three ways: the author's SENT copy, an INBOX copy for every LOCAL recipient (matched by their
//! projected, active email), and one `mail.outbound` event per EXTERNAL envelope address (one event per address keeps Bcc
//! private; the first carries the whole provider recipient list for a connected mailbox). `mail.delivered` (no content) tells
//! the author's and recipients' clients to refetch.
//!
//! DIFFERENCES / NOT PORTED: the Go `GetMail` Redis cache (`mc:mail:{org}:{mail}:{reader}`, 10 min) is not used (an
//! uncached read is always correct); draft attachment removal and the internal attachment-bytes route belong to the
//! attachments slice (the attachment METADATA reads here work against the legacy `attachments` table).
//!
//! STATUS: written without a compiler; never compiled or executed.

use serde::Serialize;
use sqlx::Row;
use uuid::Uuid;

use super::Store;
use super::mail::{MAX_MAIL_BODY_RUNES, MAX_MAIL_SUBJECT_RUNES, mail_preview, truncate_runes};
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{
    MailAttachmentDownloaded, MailDelivered, MailOutbound, MailOutboundAttachment,
    MailOwnerStateChanged, TYPE_MAIL_ATTACHMENT_DOWNLOADED, TYPE_MAIL_DELIVERED,
    TYPE_MAIL_OUTBOUND, TYPE_MAIL_OWNER_STATE_CHANGED,
};
use crate::outbox::{insert_outbox, insert_outbox_batch, now_iso};

pub const MAX_MAIL_DRAFTS: i64 = 200;
pub const MAX_MAIL_RECIPIENTS: usize = 50;
pub const MAX_MAIL_ADDRESS_LEN: usize = 254;
const MS: &str = "'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'";

/// `NormalizeMailAddress`: trimmed, lower-cased, at most 254 bytes, `^[^@\s]+@[^@\s]+\.[^@\s]+$`; `""` when invalid.
pub fn normalize_mail_address(raw: &str) -> String {
    let address = raw.trim().to_lowercase();
    if address.is_empty()
        || address.len() > MAX_MAIL_ADDRESS_LEN
        || address.chars().any(char::is_whitespace)
    {
        return String::new();
    }
    let mut parts = address.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        return String::new();
    };
    // domain = [^@\s]+ "." [^@\s]+ : some '.' with a non-empty part on both sides.
    let has_dot = domain
        .char_indices()
        .any(|(index, ch)| ch == '.' && index > 0 && index + 1 < domain.len());
    if local.is_empty() || !has_dot {
        String::new()
    } else {
        address
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAddress {
    pub kind: &'static str,
    pub position: i32,
    pub address: String,
    pub user_id: Option<Uuid>,
}

/// `draftAddresses`: what a draft keeps (trimmed, non-empty, at most 254 bytes), per kind position, NOT normalised.
pub fn draft_addresses(to: &[String], cc: &[String], bcc: &[String]) -> Vec<ResolvedAddress> {
    let mut out = Vec::new();
    for (kind, list) in [("TO", to), ("CC", cc), ("BCC", bcc)] {
        let mut position = 0;
        for raw in list {
            let address = raw.trim();
            if address.is_empty() || address.len() > MAX_MAIL_ADDRESS_LEN {
                continue;
            }
            out.push(ResolvedAddress {
                kind,
                position,
                address: address.to_owned(),
                user_id: None,
            });
            position += 1;
        }
    }
    out
}

/// `splitMailDelivery`: distinct local user ids (author excluded) and distinct external addresses, in typed order.
pub fn split_mail_delivery(
    recipients: &[ResolvedAddress],
    author: Uuid,
) -> (Vec<Uuid>, Vec<String>) {
    let (mut locals, mut externals) = (Vec::new(), Vec::new());
    let mut seen_users = vec![author];
    for recipient in recipients {
        match recipient.user_id {
            Some(user) => {
                if !seen_users.contains(&user) {
                    seen_users.push(user);
                    locals.push(user);
                }
            }
            None => {
                if !externals.contains(&recipient.address) {
                    externals.push(recipient.address.clone());
                }
            }
        }
    }
    (locals, externals)
}

/// `relayRecipients`: envelope addresses for SMTP, minus the author's own address, de-duplicated.
pub fn relay_recipients(recipients: &[ResolvedAddress], author_address: &str) -> Vec<String> {
    let mut seen = vec![author_address.to_lowercase()];
    let mut out = Vec::new();
    for recipient in recipients {
        if seen.contains(&recipient.address) {
            continue;
        }
        seen.push(recipient.address.clone());
        out.push(recipient.address.clone());
    }
    out
}

/// `splitExternalsByKind`.
pub fn split_externals_by_kind(
    recipients: &[ResolvedAddress],
    externals: &[String],
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut to, mut cc, mut bcc) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen: Vec<&str> = Vec::new();
    for recipient in recipients {
        if !externals.contains(&recipient.address) || seen.contains(&recipient.address.as_str()) {
            continue;
        }
        seen.push(&recipient.address);
        match recipient.kind {
            "TO" => to.push(recipient.address.clone()),
            "CC" => cc.push(recipient.address.clone()),
            _ => bcc.push(recipient.address.clone()),
        }
    }
    (to, cc, bcc)
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailDraftDto {
    #[serde(rename = "mailId")]
    pub mail_id: String,
    pub preview: String,
    pub to: Vec<String>,
    #[serde(rename = "attachmentCount")]
    pub attachment_count: i64,
    #[serde(rename = "updatedAt")]
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailRecipientDto {
    pub kind: String,
    pub address: String,
    #[serde(rename = "userId")]
    pub user_id: Option<String>,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailAttachmentDto {
    pub id: String,
    pub filename: String,
    pub mime: String,
    #[serde(rename = "sizeBytes")]
    pub size_bytes: i64,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct MailDto {
    #[serde(rename = "mailId")]
    pub mail_id: String,
    pub status: String,
    pub folder: String,
    #[serde(rename = "fromAddress")]
    pub from_address: String,
    #[serde(rename = "fromName")]
    pub from_name: String,
    #[serde(rename = "fromUserId")]
    pub from_user_id: Option<String>,
    pub subject: String,
    #[serde(rename = "bodyText")]
    pub body_text: String,
    #[serde(rename = "bodyHtml")]
    pub body_html: Option<String>,
    pub recipients: Vec<MailRecipientDto>,
    pub attachments: Vec<MailAttachmentDto>,
    #[serde(rename = "sentAt")]
    pub sent_at: String,
    #[serde(rename = "readAt")]
    pub read_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SendMailResult {
    #[serde(rename = "mailId")]
    pub mail_id: String,
    #[serde(rename = "sentAt")]
    pub sent_at: String,
    #[serde(rename = "deliveredInApp")]
    pub delivered_in_app: usize,
    #[serde(rename = "queuedExternal")]
    pub queued_external: usize,
}

#[derive(Debug, Clone, Default)]
pub struct MailInput {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body_text: String,
}

#[derive(Debug, Clone, Default)]
pub struct InboundMail {
    pub org: Uuid,
    pub external_message_id: String,
    pub from_address: String,
    pub from_name: String,
    pub subject: String,
    pub body_text: String,
    pub body_html: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    /// RFC 3339 text already validated by the route, or `None` for "now".
    pub sent_at: Option<String>,
}

/// `requireOwnDraft`: FOR UPDATE; `NotFound` / `Forbidden` / `MailAlreadySent`.
async fn require_own_draft(
    tx: &mut bliss_db::Tx,
    org: Uuid,
    user: Uuid,
    mail: Uuid,
) -> Result<(), StoreError> {
    let row = sqlx::query(
        "SELECT author_user_id, status FROM mail_messages WHERE id = $1 AND org_id = $2 FOR UPDATE",
    )
    .bind(mail)
    .bind(org)
    .fetch_optional(tx.conn())
    .await?;
    let Some(row) = row else {
        return Err(StoreError::NotFound);
    };
    let author: Option<Uuid> = row.try_get("author_user_id")?;
    let status: String = row.try_get("status")?;
    if author != Some(user) {
        return Err(StoreError::Forbidden);
    }
    if status != "DRAFT" {
        return Err(StoreError::MailAlreadySent);
    }
    Ok(())
}

/// `resolveMailRecipients`: validate, normalise, cap at 50 across TO/CC/BCC, and match each address to an ACTIVE projected
/// member of the org (resolved ONCE, at send time).
async fn resolve_mail_recipients(
    tx: &mut bliss_db::Tx,
    org: Uuid,
    to: &[String],
    cc: &[String],
    bcc: &[String],
) -> Result<Vec<ResolvedAddress>, StoreError> {
    let mut out: Vec<ResolvedAddress> = Vec::new();
    let mut total = 0usize;
    for (kind, list) in [("TO", to), ("CC", cc), ("BCC", bcc)] {
        for (index, raw) in list.iter().enumerate() {
            let address = normalize_mail_address(raw);
            if address.is_empty() {
                return Err(StoreError::MailInvalidAddress(raw.trim().to_owned()));
            }
            total += 1;
            if total > MAX_MAIL_RECIPIENTS {
                return Err(StoreError::MailTooManyAddrs);
            }
            out.push(ResolvedAddress {
                kind,
                position: index as i32,
                address,
                user_id: None,
            });
        }
    }
    if out.is_empty() {
        return Err(StoreError::MailNoRecipients);
    }
    let addresses: Vec<String> = out.iter().map(|r| r.address.clone()).collect();
    let rows = sqlx::query(
        "SELECT lower(email) AS email, user_id FROM user_projection \
          WHERE org_id = $1 AND email IS NOT NULL AND active AND lower(email) = ANY($2::text[])",
    )
    .bind(org)
    .bind(&addresses)
    .fetch_all(tx.conn())
    .await?;
    let mut local: Vec<(String, Uuid)> = Vec::new();
    for row in &rows {
        local.push((row.try_get("email")?, row.try_get("user_id")?));
    }
    for recipient in &mut out {
        recipient.user_id = local
            .iter()
            .find(|(email, _)| *email == recipient.address)
            .map(|(_, id)| *id);
    }
    Ok(out)
}

impl Store {
    async fn write_mail_recipients(
        &self,
        tx: &mut bliss_db::Tx,
        org: Uuid,
        mail: Uuid,
        recipients: &[ResolvedAddress],
    ) -> Result<(), StoreError> {
        sqlx::query("DELETE FROM mail_recipients WHERE mail_id = $1 AND org_id = $2")
            .bind(mail)
            .bind(org)
            .execute(tx.conn())
            .await?;
        if recipients.is_empty() {
            return Ok(());
        }
        let org_text = org.to_string();
        let (mut kinds, mut positions, mut encs, mut users) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for recipient in recipients {
            encs.push(
                crypto_boundary::encrypt(&self.cryptor, tx, &org_text, &recipient.address).await?,
            );
            kinds.push(recipient.kind.to_owned());
            positions.push(recipient.position);
            users.push(recipient.user_id);
        }
        sqlx::query(
            "INSERT INTO mail_recipients (mail_id, org_id, kind, position, address_enc, user_id) \
             SELECT $1, $2, u.kind, u.position, u.address_enc, u.user_id \
               FROM unnest($3::text[], $4::int[], $5::bytea[], $6::uuid[]) AS u(kind, position, address_enc, user_id) \
             ON CONFLICT (mail_id, kind, position) DO UPDATE SET address_enc = EXCLUDED.address_enc, user_id = EXCLUDED.user_id",
        )
        .bind(mail)
        .bind(org)
        .bind(&kinds)
        .bind(&positions)
        .bind(&encs)
        .bind(&users)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `upsertMailInboxItem`.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the legacy Go signature; a parameter struct is a refactor for after parity validation"
    )]
    async fn upsert_mail_inbox_item(
        &self,
        tx: &mut bliss_db::Tx,
        org: Uuid,
        owner: Uuid,
        mail: Uuid,
        peer: Option<Uuid>,
        preview: &str,
        badge: Option<&str>,
        last_event_at: Option<&str>,
        inc_unread: i32,
    ) -> Result<(), StoreError> {
        let preview_enc =
            crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), preview).await?;
        sqlx::query(
            "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, last_event_at, \
                unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
             VALUES ($1, $2, 'MAIL', $3, $4, NULL, $5, COALESCE($6::text::timestamptz, now()), $7, $8, false, false, now()) \
             ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), preview = NULL, \
                preview_enc = EXCLUDED.preview_enc, unread_count = inbox_items.unread_count + $7, \
                status_badge = COALESCE(EXCLUDED.status_badge, inbox_items.status_badge), updated_at = now()",
        )
        .bind(org)
        .bind(owner)
        .bind(mail)
        .bind(peer)
        .bind(&preview_enc)
        .bind(last_event_at)
        .bind(inc_unread)
        .bind(badge)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `deliverMailToOwners`: INBOX copy + inbox row (+1 unread by default) for each local owner.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors the legacy Go signature; a parameter struct is a refactor for after parity validation"
    )]
    async fn deliver_mail_to_owners(
        &self,
        tx: &mut bliss_db::Tx,
        org: Uuid,
        mail: Uuid,
        owners: &[Uuid],
        peer: Option<Uuid>,
        preview: &str,
        last_event_at: Option<&str>,
        inc_unread: i32,
    ) -> Result<(), StoreError> {
        if owners.is_empty() {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO mail_deliveries (mail_id, owner_user_id, org_id, folder) \
             SELECT $1, u.owner_user_id, $2, 'INBOX' FROM unnest($3::uuid[]) AS u(owner_user_id) \
             ON CONFLICT (mail_id, owner_user_id) DO NOTHING",
        )
        .bind(mail)
        .bind(org)
        .bind(owners)
        .execute(tx.conn())
        .await?;
        let preview_enc =
            crypto_boundary::encrypt(&self.cryptor, tx, &org.to_string(), preview).await?;
        sqlx::query(
            "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, last_event_at, \
                unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
             SELECT $1, u.owner_user_id, 'MAIL', $2, $3, NULL, $4, COALESCE($5::text::timestamptz, now()), $6, NULL, false, false, now() \
               FROM unnest($7::uuid[]) AS u(owner_user_id) \
             ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), preview = NULL, \
                preview_enc = EXCLUDED.preview_enc, unread_count = inbox_items.unread_count + $6, \
                status_badge = COALESCE(EXCLUDED.status_badge, inbox_items.status_badge), updated_at = now()",
        )
        .bind(org)
        .bind(mail)
        .bind(peer)
        .bind(&preview_enc)
        .bind(last_event_at)
        .bind(inc_unread)
        .bind(owners)
        .execute(tx.conn())
        .await?;
        Ok(())
    }

    /// `CreateMailDraft`: an empty draft plus the author's SENT-folder delivery row.
    pub async fn create_mail_draft(&self, org: Uuid, user: Uuid) -> Result<Uuid, StoreError> {
        let mail = Uuid::now_v7();
        let mut tx = self.begin_org(org).await?;
        sqlx::query("INSERT INTO mail_messages (id, org_id, status, author_user_id) VALUES ($1, $2, 'DRAFT', $3)")
            .bind(mail)
            .bind(org)
            .bind(user)
            .execute(tx.conn())
            .await?;
        sqlx::query("INSERT INTO mail_deliveries (mail_id, owner_user_id, org_id, folder) VALUES ($1, $2, $3, 'SENT') ON CONFLICT (mail_id, owner_user_id) DO NOTHING")
            .bind(mail)
            .bind(user)
            .bind(org)
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(mail)
    }

    /// `DiscardMailDraft`.
    pub async fn discard_mail_draft(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        require_own_draft(&mut tx, org, user, mail).await?;
        let removed = sqlx::query(
            "DELETE FROM mail_messages WHERE id = $1 AND org_id = $2 AND status = 'DRAFT'",
        )
        .bind(mail)
        .bind(org)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if removed == 0 {
            return Err(StoreError::MailAlreadySent);
        }
        tx.commit().await?;
        Ok(())
    }

    /// `SaveMailDraft`: lenient (addresses are not validated until send); extends the TTL of the draft's uncommitted
    /// attachments so a long-open composer does not lose them.
    pub async fn save_mail_draft(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
        input: &MailInput,
        attachment_ttl_seconds: f64,
    ) -> Result<(), StoreError> {
        if input.subject.chars().count() > MAX_MAIL_SUBJECT_RUNES {
            return Err(StoreError::MailSubjectTooLong);
        }
        if input.body_text.chars().count() > MAX_MAIL_BODY_RUNES {
            return Err(StoreError::MailBodyTooLong);
        }
        let typed = draft_addresses(&input.to, &input.cc, &input.bcc);
        if typed.len() > MAX_MAIL_RECIPIENTS {
            return Err(StoreError::MailTooManyAddrs);
        }
        let mut tx = self.begin_org(org).await?;
        require_own_draft(&mut tx, org, user, mail).await?;
        let org_text = org.to_string();
        let subject_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.subject).await?;
        let body_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.body_text).await?;
        sqlx::query("UPDATE mail_messages SET subject_enc = $3, body_text_enc = $4, updated_at = now() WHERE id = $1 AND org_id = $2 AND status = 'DRAFT'")
            .bind(mail)
            .bind(org)
            .bind(&subject_enc)
            .bind(&body_enc)
            .execute(tx.conn())
            .await?;
        sqlx::query("DELETE FROM mail_recipients WHERE mail_id = $1 AND org_id = $2")
            .bind(mail)
            .bind(org)
            .execute(tx.conn())
            .await?;
        if !typed.is_empty() {
            let (mut kinds, mut positions, mut encs) = (Vec::new(), Vec::new(), Vec::new());
            for recipient in &typed {
                encs.push(
                    crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &recipient.address)
                        .await?,
                );
                kinds.push(recipient.kind.to_owned());
                positions.push(recipient.position);
            }
            sqlx::query(
                "INSERT INTO mail_recipients (mail_id, org_id, kind, position, address_enc, user_id) \
                 SELECT $1, $2, u.kind, u.position, u.address_enc, NULL \
                   FROM unnest($3::text[], $4::int[], $5::bytea[]) AS u(kind, position, address_enc)",
            )
            .bind(mail)
            .bind(org)
            .bind(&kinds)
            .bind(&positions)
            .bind(&encs)
            .execute(tx.conn())
            .await?;
        }
        if attachment_ttl_seconds > 0.0 {
            sqlx::query(
                "UPDATE attachments SET expires_at = now() + make_interval(secs => $3) \
                  WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2 AND expires_at IS NOT NULL",
            )
            .bind(org)
            .bind(mail)
            .bind(attachment_ttl_seconds)
            .execute(tx.conn())
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// `ListMailDrafts`: the caller's non-empty drafts (an untouched composer is hidden), newest first, cap 200.
    pub async fn list_mail_drafts(
        &self,
        org: Uuid,
        user: Uuid,
    ) -> Result<Vec<MailDraftDto>, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let sql = format!(
            "SELECT m.id, m.subject_enc, m.body_text_enc, to_char(m.updated_at AT TIME ZONE 'UTC', {MS}) AS updated, \
                    (SELECT count(*) FROM attachments a WHERE a.org_id = m.org_id AND a.scope = 'mail' AND a.scope_id = m.id AND a.role = 'file') AS attachments, \
                    EXISTS (SELECT 1 FROM mail_recipients r WHERE r.mail_id = m.id) AS has_recipients \
               FROM mail_messages m WHERE m.author_user_id = $1 AND m.org_id = $2 AND m.status = 'DRAFT' \
              ORDER BY m.updated_at DESC LIMIT $3"
        );
        let rows = sqlx::query(&sql)
            .bind(user)
            .bind(org)
            .bind(MAX_MAIL_DRAFTS)
            .fetch_all(tx.conn())
            .await?;
        let org_text = org.to_string();
        let mut out: Vec<MailDraftDto> = Vec::new();
        for row in &rows {
            let subject_enc: Option<Vec<u8>> = row.try_get("subject_enc")?;
            let body_enc: Option<Vec<u8>> = row.try_get("body_text_enc")?;
            let attachments: i64 = row.try_get("attachments")?;
            let has_recipients: bool = row.try_get("has_recipients")?;
            if subject_enc.is_none() && body_enc.is_none() && !has_recipients && attachments == 0 {
                continue;
            }
            let subject = match &subject_enc {
                Some(blob) => {
                    crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org_text,
                        Some(blob.as_slice()),
                        None,
                    )
                    .await?
                }
                None => String::new(),
            };
            let body = match &body_enc {
                Some(blob) => {
                    crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org_text,
                        Some(blob.as_slice()),
                        None,
                    )
                    .await?
                }
                None => String::new(),
            };
            out.push(MailDraftDto {
                mail_id: row.try_get::<Uuid, _>("id")?.to_string(),
                preview: mail_preview(&subject, &body),
                to: Vec::new(),
                attachment_count: attachments,
                updated_at: row.try_get("updated")?,
            });
        }
        if !out.is_empty() {
            let ids: Vec<Uuid> = out
                .iter()
                .filter_map(|d| Uuid::parse_str(&d.mail_id).ok())
                .collect();
            let recipient_rows = sqlx::query(
                "SELECT mail_id, address_enc FROM mail_recipients WHERE org_id = $1 AND mail_id = ANY($2::uuid[]) AND kind = 'TO' ORDER BY mail_id, position",
            )
            .bind(org)
            .bind(&ids)
            .fetch_all(tx.conn())
            .await?;
            for row in &recipient_rows {
                let mail: Uuid = row.try_get("mail_id")?;
                let enc: Option<Vec<u8>> = row.try_get("address_enc")?;
                let address = match &enc {
                    Some(blob) => {
                        crypto_boundary::decrypt_column(
                            &self.cryptor,
                            &mut tx,
                            &org_text,
                            Some(blob.as_slice()),
                            None,
                        )
                        .await?
                    }
                    None => String::new(),
                };
                if let Some(draft) = out.iter_mut().find(|d| d.mail_id == mail.to_string()) {
                    draft.to.push(address);
                }
            }
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `SendMail`.
    pub async fn send_mail(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
        input: &MailInput,
    ) -> Result<SendMailResult, StoreError> {
        if input.subject.chars().count() > MAX_MAIL_SUBJECT_RUNES {
            return Err(StoreError::MailSubjectTooLong);
        }
        if input.body_text.chars().count() > MAX_MAIL_BODY_RUNES {
            return Err(StoreError::MailBodyTooLong);
        }
        let sent_at = now_iso();
        let mut tx = self.begin_org(org).await?;
        // loadSendableDraft
        let row = sqlx::query(
            "SELECT m.author_user_id, m.status, COALESCE(up.email, '') AS email, COALESCE(up.display_name, up.username, '') AS name \
               FROM mail_messages m LEFT JOIN user_projection up ON up.user_id = m.author_user_id \
              WHERE m.id = $1 AND m.org_id = $2 FOR UPDATE OF m",
        )
        .bind(mail)
        .bind(org)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let author: Option<Uuid> = row.try_get("author_user_id")?;
        let status: String = row.try_get("status")?;
        let (author_address, author_name): (String, String) =
            (row.try_get("email")?, row.try_get("name")?);
        if author != Some(user) {
            return Err(StoreError::Forbidden);
        }
        if status != "DRAFT" {
            return Err(StoreError::MailAlreadySent);
        }
        let recipients =
            resolve_mail_recipients(&mut tx, org, &input.to, &input.cc, &input.bcc).await?;

        // writeSentMail
        let org_text = org.to_string();
        let subject_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.subject).await?;
        let body_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.body_text).await?;
        let from_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &author_address).await?;
        let name_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &author_name).await?;
        let updated = sqlx::query(
            "UPDATE mail_messages SET status = 'SENT', subject_enc = $3, body_text_enc = $4, from_address_enc = $5, from_name_enc = $6, \
                    sent_at = $7::text::timestamptz, updated_at = now() WHERE id = $1 AND org_id = $2 AND status = 'DRAFT'",
        )
        .bind(mail)
        .bind(org)
        .bind(&subject_enc)
        .bind(&body_enc)
        .bind(&from_enc)
        .bind(&name_enc)
        .bind(&sent_at)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::MailAlreadySent);
        }
        self.write_mail_recipients(&mut tx, org, mail, &recipients)
            .await?;
        // The files are now committed: stop their upload TTL.
        sqlx::query("UPDATE attachments SET expires_at = NULL WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2")
            .bind(org)
            .bind(mail)
            .execute(tx.conn())
            .await?;

        let preview = mail_preview(&input.subject, &input.body_text);
        let (locals, externals) = split_mail_delivery(&recipients, user);
        // deliverMailInApp: the author's SENT row (peer = first local recipient), each local's INBOX row, `mail.delivered`.
        self.upsert_mail_inbox_item(
            &mut tx,
            org,
            user,
            mail,
            locals.first().copied(),
            &preview,
            Some("SENT"),
            Some(&sent_at),
            0,
        )
        .await?;
        self.deliver_mail_to_owners(
            &mut tx,
            org,
            mail,
            &locals,
            Some(user),
            &preview,
            Some(&sent_at),
            1,
        )
        .await?;
        if !locals.is_empty() {
            let mut members = vec![user.to_string()];
            members.extend(locals.iter().map(Uuid::to_string));
            let event = MailDelivered {
                kind_type: TYPE_MAIL_DELIVERED.to_owned(),
                event_id: Uuid::now_v7().to_string(),
                org_id: org_text.clone(),
                occurred_at: now_iso(),
                mail_id: mail.to_string(),
                sender_id: user.to_string(),
                members,
            };
            insert_outbox(&mut tx, &mail.to_string(), &event).await?;
        }

        // queueMailOutbound
        let relay = relay_recipients(&recipients, &author_address);
        if !relay.is_empty() {
            let attachment_rows = sqlx::query(
                "SELECT id, filename, filename_enc, mime, size_bytes FROM attachments \
                  WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2 AND role = 'file' ORDER BY created_at",
            )
            .bind(org)
            .bind(mail)
            .fetch_all(tx.conn())
            .await?;
            let mut attachments = Vec::new();
            for row in &attachment_rows {
                let enc: Option<Vec<u8>> = row.try_get("filename_enc")?;
                let plain: Option<String> = row.try_get("filename")?;
                attachments.push(MailOutboundAttachment {
                    id: row.try_get::<Uuid, _>("id")?.to_string(),
                    filename: crypto_boundary::decrypt_column(
                        &self.cryptor,
                        &mut tx,
                        &org_text,
                        enc.as_deref(),
                        plain,
                    )
                    .await?,
                    mime: row.try_get("mime")?,
                    size_bytes: row.try_get("size_bytes")?,
                });
            }
            let to: Vec<String> = recipients
                .iter()
                .filter(|r| r.kind == "TO")
                .map(|r| r.address.clone())
                .collect();
            let cc: Vec<String> = recipients
                .iter()
                .filter(|r| r.kind == "CC")
                .map(|r| r.address.clone())
                .collect();
            let (provider_to, provider_cc, provider_bcc) =
                split_externals_by_kind(&recipients, &externals);
            let events: Vec<MailOutbound> = relay
                .iter()
                .enumerate()
                .map(|(index, envelope)| MailOutbound {
                    kind_type: TYPE_MAIL_OUTBOUND.to_owned(),
                    event_id: Uuid::now_v7().to_string(),
                    org_id: org_text.clone(),
                    occurred_at: sent_at.clone(),
                    mail_id: mail.to_string(),
                    envelope: envelope.clone(),
                    author_id: user.to_string(),
                    from_address: author_address.clone(),
                    from_name: author_name.clone(),
                    to: (!to.is_empty()).then(|| to.clone()),
                    cc: (!cc.is_empty()).then(|| cc.clone()),
                    subject: input.subject.clone(),
                    body_text: input.body_text.clone(),
                    provider_copy: index == 0,
                    provider_to: if index == 0 {
                        provider_to.clone()
                    } else {
                        Vec::new()
                    },
                    provider_cc: if index == 0 {
                        provider_cc.clone()
                    } else {
                        Vec::new()
                    },
                    provider_bcc: if index == 0 {
                        provider_bcc.clone()
                    } else {
                        Vec::new()
                    },
                    attachments: attachments.clone(),
                })
                .collect();
            insert_outbox_batch(&mut tx, &mail.to_string(), &events).await?;
        }
        tx.commit().await?;
        Ok(SendMailResult {
            mail_id: mail.to_string(),
            sent_at,
            delivered_in_app: locals.len(),
            queued_external: externals.len(),
        })
    }

    /// `SetMailExternalRef`: backfill the provider's `internetMessageId` once, on a locally SENT mail.
    pub async fn set_mail_external_ref(
        &self,
        org: Uuid,
        mail: Uuid,
        external: &str,
    ) -> Result<(), StoreError> {
        let external = external.trim();
        if external.is_empty() {
            return Ok(());
        }
        let mut tx = self.begin_bypass().await?;
        sqlx::query(
            "UPDATE mail_messages SET external_message_id = $3, updated_at = now() \
              WHERE id = $1 AND org_id = $2 AND status = 'SENT' AND external_message_id IS NULL",
        )
        .bind(mail)
        .bind(org)
        .bind(external)
        .execute(tx.conn())
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `DeliverInboundMail`: mail from OUTSIDE, already parsed. Returns `(mail id, delivered count)`; a repeat of the same
    /// external message id is `Err(MailDuplicate(existing id))`. To/Cc only (no Bcc exists inbound); at least one local
    /// recipient is required.
    pub async fn deliver_inbound_mail(
        &self,
        input: &InboundMail,
    ) -> Result<(Uuid, usize), StoreError> {
        let from = normalize_mail_address(&input.from_address);
        if from.is_empty() {
            return Err(StoreError::MailInvalidAddress(
                input.from_address.trim().to_owned(),
            ));
        }
        if input.external_message_id.trim().is_empty() {
            return Err(StoreError::MailInvalidAddress(String::new()));
        }
        let subject = truncate_runes(&input.subject, MAX_MAIL_SUBJECT_RUNES);
        let body = truncate_runes(&input.body_text, MAX_MAIL_BODY_RUNES);
        let org = input.org;
        let org_text = org.to_string();
        let mail = Uuid::now_v7();
        let external = input.external_message_id.trim();
        let mut tx = self.begin_bypass().await?;
        let existing: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM mail_messages WHERE org_id = $1 AND external_message_id = $2",
        )
        .bind(org)
        .bind(external)
        .fetch_optional(tx.conn())
        .await?;
        if let Some(existing) = existing {
            return Err(StoreError::MailDuplicate(existing.to_string()));
        }
        let recipients = resolve_mail_recipients(&mut tx, org, &input.to, &input.cc, &[]).await?;
        let (locals, _) = split_mail_delivery(&recipients, Uuid::nil());
        if locals.is_empty() {
            return Err(StoreError::MailNoDeliverable);
        }
        let from_enc = crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &from).await?;
        let name_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.from_name).await?;
        let subject_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &subject).await?;
        let body_enc = crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &body).await?;
        let html_enc = if input.body_html.is_empty() {
            None
        } else {
            Some(
                crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &input.body_html)
                    .await?,
            )
        };
        let inserted = sqlx::query(
            "INSERT INTO mail_messages (id, org_id, status, from_address_enc, from_name_enc, subject_enc, body_text_enc, body_html_enc, \
                external_message_id, sent_at) \
             VALUES ($1, $2, 'RECEIVED', $3, $4, $5, $6, $7, $8, COALESCE($9::text::timestamptz, now())) \
             ON CONFLICT (org_id, external_message_id) WHERE external_message_id IS NOT NULL DO NOTHING",
        )
        .bind(mail)
        .bind(org)
        .bind(&from_enc)
        .bind(&name_enc)
        .bind(&subject_enc)
        .bind(&body_enc)
        .bind(&html_enc)
        .bind(external)
        .bind(input.sent_at.as_deref())
        .execute(tx.conn())
        .await?
        .rows_affected();
        if inserted == 0 {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM mail_messages WHERE org_id = $1 AND external_message_id = $2",
            )
            .bind(org)
            .bind(external)
            .fetch_optional(tx.conn())
            .await?;
            return Err(StoreError::MailDuplicate(
                existing.map(|id| id.to_string()).unwrap_or_default(),
            ));
        }
        self.write_mail_recipients(&mut tx, org, mail, &recipients)
            .await?;
        let preview = mail_preview(&subject, &body);
        self.deliver_mail_to_owners(
            &mut tx,
            org,
            mail,
            &locals,
            None,
            &preview,
            input.sent_at.as_deref(),
            1,
        )
        .await?;
        let event = MailDelivered {
            kind_type: TYPE_MAIL_DELIVERED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org_text,
            occurred_at: now_iso(),
            mail_id: mail.to_string(),
            sender_id: String::new(),
            members: locals.iter().map(Uuid::to_string).collect(),
        };
        insert_outbox(&mut tx, &mail.to_string(), &event).await?;
        tx.commit().await?;
        Ok((mail, locals.len()))
    }

    /// `GetMail`: one mail as seen by ONE reader (their folder and read state). Bcc recipients are visible only to the author
    /// and to the Bcc'd person themself.
    pub async fn get_mail(&self, org: Uuid, user: Uuid, mail: Uuid) -> Result<MailDto, StoreError> {
        let mut tx = self.begin_org(org).await?;
        let sql = format!(
            "SELECT d.folder, to_char(d.read_at AT TIME ZONE 'UTC', {MS}) AS read_at, m.status, m.author_user_id, \
                    to_char(m.sent_at AT TIME ZONE 'UTC', {MS}) AS sent_at, m.from_address_enc, m.from_name_enc, m.subject_enc, \
                    m.body_text_enc, m.body_html_enc \
               FROM mail_deliveries d JOIN mail_messages m ON m.id = d.mail_id AND m.org_id = d.org_id \
              WHERE d.mail_id = $1 AND d.owner_user_id = $2 AND d.org_id = $3"
        );
        let row = sqlx::query(&sql)
            .bind(mail)
            .bind(user)
            .bind(org)
            .fetch_optional(tx.conn())
            .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let org_text = org.to_string();
        let author: Option<Uuid> = row.try_get("author_user_id")?;
        let from_enc: Option<Vec<u8>> = row.try_get("from_address_enc")?;
        let name_enc: Option<Vec<u8>> = row.try_get("from_name_enc")?;
        let subject_enc: Option<Vec<u8>> = row.try_get("subject_enc")?;
        let body_enc: Option<Vec<u8>> = row.try_get("body_text_enc")?;
        let html_enc: Option<Vec<u8>> = row.try_get("body_html_enc")?;
        let is_author = author == Some(user);
        let mut out = MailDto {
            mail_id: mail.to_string(),
            status: row.try_get("status")?,
            folder: row.try_get("folder")?,
            from_address: String::new(),
            from_name: String::new(),
            from_user_id: author.map(|a| a.to_string()),
            subject: String::new(),
            body_text: String::new(),
            body_html: None,
            recipients: Vec::new(),
            attachments: Vec::new(),
            sent_at: row
                .try_get::<Option<String>, _>("sent_at")?
                .unwrap_or_default(),
            read_at: row.try_get("read_at")?,
        };
        macro_rules! open {
            ($blob:expr) => {
                match &$blob {
                    Some(blob) => {
                        crypto_boundary::decrypt_column(
                            &self.cryptor,
                            &mut tx,
                            &org_text,
                            Some(blob.as_slice()),
                            None,
                        )
                        .await?
                    }
                    None => String::new(),
                }
            };
        }
        out.from_address = open!(from_enc);
        out.from_name = open!(name_enc);
        out.subject = open!(subject_enc);
        out.body_text = open!(body_enc);
        if html_enc.is_some() {
            out.body_html = Some(open!(html_enc));
        }
        let recipient_rows = sqlx::query(
            "SELECT r.kind, r.address_enc, r.user_id, COALESCE(up.display_name, up.username) AS name \
               FROM mail_recipients r LEFT JOIN user_projection up ON up.user_id = r.user_id \
              WHERE r.mail_id = $1 AND r.org_id = $2 AND ($3 OR r.kind <> 'BCC' OR r.user_id = $4) \
              ORDER BY CASE r.kind WHEN 'TO' THEN 0 WHEN 'CC' THEN 1 ELSE 2 END, r.position",
        )
        .bind(mail)
        .bind(org)
        .bind(is_author)
        .bind(user)
        .fetch_all(tx.conn())
        .await?;
        for row in &recipient_rows {
            let enc: Option<Vec<u8>> = row.try_get("address_enc")?;
            out.recipients.push(MailRecipientDto {
                kind: row.try_get("kind")?,
                address: open!(enc),
                user_id: row
                    .try_get::<Option<Uuid>, _>("user_id")?
                    .map(|u| u.to_string()),
                display_name: row.try_get("name")?,
            });
        }
        let attachment_rows = sqlx::query(
            "SELECT id, filename, filename_enc, mime, size_bytes FROM attachments \
              WHERE org_id = $1 AND scope = 'mail' AND scope_id = $2 AND role = 'file' ORDER BY created_at",
        )
        .bind(org)
        .bind(mail)
        .fetch_all(tx.conn())
        .await?;
        for row in &attachment_rows {
            let enc: Option<Vec<u8>> = row.try_get("filename_enc")?;
            let plain: Option<String> = row.try_get("filename")?;
            out.attachments.push(MailAttachmentDto {
                id: row.try_get::<Uuid, _>("id")?.to_string(),
                filename: crypto_boundary::decrypt_column(
                    &self.cryptor,
                    &mut tx,
                    &org_text,
                    enc.as_deref(),
                    plain,
                )
                .await?,
                mime: row.try_get("mime")?,
                size_bytes: row.try_get("size_bytes")?,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// `MarkMailRead`: the reader's own read state, their inbox unread to 0, and `mail.owner_state_changed` (isRead) so
    /// integrations-svc mirrors it into their own mailbox.
    pub async fn mark_mail_read(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let updated = sqlx::query(
            "UPDATE mail_deliveries SET read_at = COALESCE(read_at, now()) WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3",
        )
        .bind(mail)
        .bind(user)
        .bind(org)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::NotFound);
        }
        sqlx::query("UPDATE inbox_items SET unread_count = 0, updated_at = now() WHERE owner_user_id = $1 AND item_kind = 'MAIL' AND ref_id = $2")
            .bind(user)
            .bind(mail)
            .execute(tx.conn())
            .await?;
        let event = MailOwnerStateChanged {
            kind_type: TYPE_MAIL_OWNER_STATE_CHANGED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            mail_id: mail.to_string(),
            owner_user_id: user.to_string(),
            is_read: Some(true),
            hidden: None,
        };
        insert_outbox(&mut tx, &mail.to_string(), &event).await?;
        tx.commit().await?;
        Ok(())
    }

    /// `SetMailReadForOwner` (integrations-svc mirrors the provider's own read state back; no event, so no echo loop).
    pub async fn set_mail_read_for_owner(
        &self,
        org: Uuid,
        owner: Uuid,
        mail: Uuid,
        is_read: bool,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let updated = sqlx::query(
            "UPDATE mail_deliveries SET read_at = CASE WHEN $4 THEN COALESCE(read_at, now()) ELSE NULL END \
              WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3",
        )
        .bind(mail)
        .bind(owner)
        .bind(org)
        .bind(is_read)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::NotFound);
        }
        sqlx::query("UPDATE inbox_items SET unread_count = $3, updated_at = now() WHERE owner_user_id = $1 AND item_kind = 'MAIL' AND ref_id = $2")
            .bind(owner)
            .bind(mail)
            .bind(i32::from(!is_read))
            .execute(tx.conn())
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// `HideMailForOwner` (integrations-svc mirrors a delete made in the provider mailbox; no event).
    pub async fn hide_mail_for_owner(
        &self,
        org: Uuid,
        owner: Uuid,
        mail: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_bypass().await?;
        let updated = sqlx::query(
            "UPDATE inbox_items SET hidden_for_owner = true, updated_at = now() \
              WHERE owner_user_id = $1 AND item_kind = 'MAIL' AND ref_id = $2 AND org_id = $3",
        )
        .bind(owner)
        .bind(mail)
        .bind(org)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if updated == 0 {
            return Err(StoreError::NotFound);
        }
        tx.commit().await?;
        Ok(())
    }

    /// `RecordMailAttachmentDownload`: "download INITIATED" (the bytes are served elsewhere); only a reader of the mail.
    pub async fn record_mail_attachment_download(
        &self,
        org: Uuid,
        user: Uuid,
        mail: Uuid,
        attachment: Uuid,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_org(org).await?;
        let reader: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM mail_deliveries WHERE mail_id = $1 AND owner_user_id = $2 AND org_id = $3)")
            .bind(mail)
            .bind(user)
            .bind(org)
            .fetch_one(tx.conn())
            .await?;
        if !reader {
            return Err(StoreError::Forbidden);
        }
        let row = sqlx::query(
            "SELECT mime, size_bytes, filename, filename_enc FROM attachments \
              WHERE id = $1 AND org_id = $2 AND scope = 'mail' AND scope_id = $3 AND role = 'file'",
        )
        .bind(attachment)
        .bind(org)
        .bind(mail)
        .fetch_optional(tx.conn())
        .await?;
        let Some(row) = row else {
            return Err(StoreError::NotFound);
        };
        let enc: Option<Vec<u8>> = row.try_get("filename_enc")?;
        let plain: Option<String> = row.try_get("filename")?;
        let filename = crypto_boundary::decrypt_column(
            &self.cryptor,
            &mut tx,
            &org.to_string(),
            enc.as_deref(),
            plain,
        )
        .await?;
        let event = MailAttachmentDownloaded {
            kind_type: TYPE_MAIL_ATTACHMENT_DOWNLOADED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org.to_string(),
            occurred_at: now_iso(),
            actor_id: user.to_string(),
            mail_id: mail.to_string(),
            attachment_id: attachment.to_string(),
            filename,
            mime: row.try_get("mime")?,
            size_bytes: row.try_get("size_bytes")?,
        };
        insert_outbox(&mut tx, &mail.to_string(), &event).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_normalisation_matches_the_go_regex() {
        assert_eq!(
            normalize_mail_address("  Ann@Example.COM "),
            "ann@example.com"
        );
        for bad in [
            "", "a@b", "a@@b.c", "a b@c.d", "@b.c", "a@.c", "a@b.", "plain", "a@b@c.d",
        ] {
            assert_eq!(normalize_mail_address(bad), "", "{bad:?}");
        }
        assert_eq!(normalize_mail_address("a@b.c"), "a@b.c");
        assert_eq!(
            normalize_mail_address(&format!("{}@x.io", "a".repeat(260))),
            ""
        );
    }

    fn address(
        kind: &'static str,
        position: i32,
        text: &str,
        user: Option<Uuid>,
    ) -> ResolvedAddress {
        ResolvedAddress {
            kind,
            position,
            address: text.to_owned(),
            user_id: user,
        }
    }

    #[test]
    fn delivery_split_excludes_the_author_and_dedupes() {
        let (author, ann) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let recipients = vec![
            address("TO", 0, "me@x.io", Some(author)),
            address("TO", 1, "ann@x.io", Some(ann)),
            address("CC", 0, "ann@x.io", Some(ann)),
            address("TO", 2, "out@y.io", None),
            address("BCC", 0, "out@y.io", None),
        ];
        let (locals, externals) = split_mail_delivery(&recipients, author);
        assert_eq!(
            (locals, externals),
            (vec![ann], vec!["out@y.io".to_owned()])
        );
        assert_eq!(
            relay_recipients(&recipients, "ME@x.io"),
            vec!["ann@x.io".to_owned(), "out@y.io".to_owned()]
        );
        let (to, cc, bcc) = split_externals_by_kind(&recipients, &["out@y.io".to_owned()]);
        assert_eq!((to, cc, bcc), (vec!["out@y.io".to_owned()], vec![], vec![]));
    }

    #[test]
    fn draft_addresses_keep_typed_order_per_kind() {
        let kept = draft_addresses(
            &["a@x.io".into(), " ".into(), "b@x.io".into()],
            &[],
            &["c@x.io".into()],
        );
        assert_eq!(
            kept.iter()
                .map(|r| (r.kind, r.position))
                .collect::<Vec<_>>(),
            vec![("TO", 0), ("TO", 1), ("BCC", 0)]
        );
    }

    #[test]
    fn mail_json_keeps_nulls() {
        let dto = MailDto {
            mail_id: "m".into(),
            status: "SENT".into(),
            folder: "INBOX".into(),
            from_address: "a@x.io".into(),
            from_name: "A".into(),
            from_user_id: None,
            subject: "s".into(),
            body_text: "b".into(),
            body_html: None,
            recipients: vec![],
            attachments: vec![],
            sent_at: "t".into(),
            read_at: None,
        };
        assert_eq!(
            serde_json::to_string(&dto).unwrap(),
            r#"{"mailId":"m","status":"SENT","folder":"INBOX","fromAddress":"a@x.io","fromName":"A","fromUserId":null,"subject":"s","bodyText":"b","bodyHtml":null,"recipients":[],"attachments":[],"sentAt":"t","readAt":null}"#
        );
    }
}
