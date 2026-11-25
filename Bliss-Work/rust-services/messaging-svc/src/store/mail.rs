//! Mail primitives the task projector needs, ports of `mail_task_assignment.go` (`DeliverTaskAssignmentMail`),
//! `mail_send.go` (`mailPreview`, `truncateRunes`, `writeMailRecipients` for one recipient), `mail_deliver.go`
//! (`deliverMailToOwners`, `upsertMailInboxItem`) and `mail_inbound.go` (`existingMailIDByExternalRef`).
//!
//! A `task.assigned` event becomes a real in-app mail from the allocator to the assignee (idempotent on the event id
//! stored as `external_message_id`), with the sender's SENT copy, the assignee's INBOX copy, both `inbox_items`
//! rows and a `mail.delivered` outbox event with `members = [sender, assignee]`.
//!
//! The rest of the mail feature (drafts, send, inbound, read state, attachments, `/internal/mail/*`) is NOT ported.
//!
//! STATUS: written without a compiler; never compiled or executed.

use uuid::Uuid;

use super::Store;
use crate::apierror::StoreError;
use crate::crypto_boundary;
use crate::events::{MailDelivered, TYPE_MAIL_DELIVERED};
use crate::outbox::{insert_outbox, now_iso};

pub const MAX_MAIL_SUBJECT_RUNES: usize = 200;
pub const MAX_MAIL_BODY_RUNES: usize = 100_000;
const MAIL_PREVIEW_RUNES: usize = 140;

/// `truncateRunes`: at most `max` runes; a longer string is cut and gets a `…` suffix.
pub fn truncate_runes(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// `mailPreview`: `subject — body` on one line, 140 runes.
pub fn mail_preview(subject: &str, body: &str) -> String {
    let subject = subject.trim();
    let body = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut preview = if subject.is_empty() {
        "(no subject)".to_owned()
    } else {
        subject.to_owned()
    };
    if !body.is_empty() {
        preview.push_str(" — ");
        preview.push_str(&body);
    }
    truncate_runes(&preview, MAIL_PREVIEW_RUNES)
}

/// `taskAssignmentMailSubject`.
pub fn task_assignment_subject(sender_username: &str, channel_name: &str, title: &str) -> String {
    let title = truncate_runes(title, MAX_MAIL_SUBJECT_RUNES);
    let who = if sender_username.is_empty() {
        "A teammate"
    } else {
        sender_username
    };
    if !channel_name.is_empty() {
        format!("BlissWork: New task assigned to {channel_name} — {title}")
    } else {
        format!("BlissWork: {who} assigned you a task — {title}")
    }
}

/// `taskAssignmentMailBody`.
pub fn task_assignment_body(
    sender_username: &str,
    channel_name: &str,
    title: &str,
    description: &str,
) -> String {
    let who = if sender_username.is_empty() {
        "A teammate"
    } else {
        sender_username
    };
    let mut body = who.to_owned();
    if !channel_name.is_empty() {
        body.push_str(&format!(" assigned a task to #{channel_name}:\n\n"));
    } else {
        body.push_str(" assigned you a task:\n\n");
    }
    body.push_str(title);
    if !description.is_empty() {
        body.push_str("\n\n");
        body.push_str(description);
    }
    truncate_runes(&body, MAX_MAIL_BODY_RUNES)
}

/// `TaskAssignmentMailInput`.
#[derive(Debug, Clone)]
pub struct TaskAssignmentMail<'a> {
    pub org: Uuid,
    pub event_id: &'a str,
    pub assignee: Uuid,
    pub sender: Uuid,
    pub sender_username: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub channel_name: &'a str,
    pub occurred_at: Option<&'a str>,
}

impl Store {
    /// `DeliverTaskAssignmentMail`. A missing projected assignee email is an ERROR (`ErrAssigneeEmailMissing`): the event
    /// is retried a bounded number of times and then parked, until auth-svc's reproject fills the address.
    pub async fn deliver_task_assignment_mail(
        &self,
        input: &TaskAssignmentMail<'_>,
    ) -> Result<(), StoreError> {
        if input.assignee == input.sender {
            return Ok(());
        }
        let subject =
            task_assignment_subject(input.sender_username, input.channel_name, input.title);
        let body = task_assignment_body(
            input.sender_username,
            input.channel_name,
            input.title,
            input.description,
        );
        let mail_id = Uuid::now_v7();
        let org_text = input.org.to_string();
        let mut tx = self.begin_bypass().await?;

        let external = input.event_id.trim();
        if !external.is_empty() {
            let existing: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM mail_messages WHERE org_id = $1 AND external_message_id = $2",
            )
            .bind(input.org)
            .bind(external)
            .fetch_optional(tx.conn())
            .await?;
            if existing.is_some() {
                tx.commit().await?;
                return Ok(());
            }
        }

        let identities = sqlx::query(
            "SELECT user_id, COALESCE(email, '') AS email, COALESCE(display_name, username, '') AS name \
               FROM user_projection WHERE org_id = $1 AND user_id = ANY($2::uuid[])",
        )
        .bind(input.org)
        .bind(vec![input.sender, input.assignee])
        .fetch_all(tx.conn())
        .await?;
        let (mut sender_address, mut sender_name, mut assignee_address) =
            (String::new(), String::new(), String::new());
        for row in &identities {
            use sqlx::Row;
            let user: Uuid = row.try_get("user_id")?;
            let email: String = row.try_get("email")?;
            let name: String = row.try_get("name")?;
            if user == input.sender {
                sender_address = email;
                sender_name = name;
            } else if user == input.assignee {
                assignee_address = email;
            }
        }
        if assignee_address.is_empty() {
            return Err(StoreError::Internal(format!(
                "task assignment mail: assignee {} in org {}: assignee has no projected email",
                input.assignee, input.org
            )));
        }

        let from_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &sender_address).await?;
        let name_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &sender_name).await?;
        let subject_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &subject).await?;
        let body_enc = crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &body).await?;
        let inserted = sqlx::query(
            "INSERT INTO mail_messages (id, org_id, status, author_user_id, from_address_enc, from_name_enc, subject_enc, \
                body_text_enc, external_message_id, sent_at) \
             VALUES ($1, $2, 'SENT', $3, $4, $5, $6, $7, $8, COALESCE($9::text::timestamptz, now())) \
             ON CONFLICT (org_id, external_message_id) WHERE external_message_id IS NOT NULL DO NOTHING",
        )
        .bind(mail_id)
        .bind(input.org)
        .bind(input.sender)
        .bind(&from_enc)
        .bind(&name_enc)
        .bind(&subject_enc)
        .bind(&body_enc)
        .bind(input.event_id)
        .bind(input.occurred_at)
        .execute(tx.conn())
        .await?
        .rows_affected();
        if inserted == 0 {
            // ErrMailDuplicate: a concurrent delivery of the same event won; nothing more to do.
            tx.commit().await?;
            return Ok(());
        }

        let address_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &assignee_address).await?;
        sqlx::query(
            "INSERT INTO mail_recipients (mail_id, org_id, kind, position, address_enc, user_id) \
             VALUES ($1, $2, 'TO', 0, $3, $4) \
             ON CONFLICT (mail_id, kind, position) DO UPDATE SET address_enc = EXCLUDED.address_enc, user_id = EXCLUDED.user_id",
        )
        .bind(mail_id)
        .bind(input.org)
        .bind(&address_enc)
        .bind(input.assignee)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "INSERT INTO mail_deliveries (mail_id, owner_user_id, org_id, folder) VALUES ($1, $2, $3, 'SENT') \
             ON CONFLICT (mail_id, owner_user_id) DO NOTHING",
        )
        .bind(mail_id)
        .bind(input.sender)
        .bind(input.org)
        .execute(tx.conn())
        .await?;

        let preview = mail_preview(&subject, &body);
        let preview_enc =
            crypto_boundary::encrypt(&self.cryptor, &mut tx, &org_text, &preview).await?;
        // The sender's own copy: peer = assignee, badge SENT, nothing unread (`upsertMailInboxItem`).
        sqlx::query(
            "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, \
                last_event_at, unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
             VALUES ($1, $2, 'MAIL', $3, $4, NULL, $5, COALESCE($6::text::timestamptz, now()), 0, 'SENT', false, false, now()) \
             ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), preview = NULL, \
                preview_enc = EXCLUDED.preview_enc, unread_count = inbox_items.unread_count + 0, \
                status_badge = COALESCE(EXCLUDED.status_badge, inbox_items.status_badge), updated_at = now()",
        )
        .bind(input.org)
        .bind(input.sender)
        .bind(mail_id)
        .bind(input.assignee)
        .bind(&preview_enc)
        .bind(input.occurred_at)
        .execute(tx.conn())
        .await?;
        // `deliverMailToOwners`: the assignee's INBOX copy and inbox row (peer = sender, +1 unread, no badge).
        sqlx::query(
            "INSERT INTO mail_deliveries (mail_id, owner_user_id, org_id, folder) VALUES ($1, $2, $3, 'INBOX') \
             ON CONFLICT (mail_id, owner_user_id) DO NOTHING",
        )
        .bind(mail_id)
        .bind(input.assignee)
        .bind(input.org)
        .execute(tx.conn())
        .await?;
        sqlx::query(
            "INSERT INTO inbox_items (org_id, owner_user_id, item_kind, ref_id, peer_user_id, preview, preview_enc, \
                last_event_at, unread_count, status_badge, hidden_for_owner, deleted_for_owner, updated_at) \
             VALUES ($1, $2, 'MAIL', $3, $4, NULL, $5, COALESCE($6::text::timestamptz, now()), 1, NULL, false, false, now()) \
             ON CONFLICT (owner_user_id, item_kind, ref_id) DO UPDATE SET \
                last_event_at = GREATEST(inbox_items.last_event_at, EXCLUDED.last_event_at), preview = NULL, \
                preview_enc = EXCLUDED.preview_enc, unread_count = inbox_items.unread_count + 1, \
                status_badge = COALESCE(EXCLUDED.status_badge, inbox_items.status_badge), updated_at = now()",
        )
        .bind(input.org)
        .bind(input.assignee)
        .bind(mail_id)
        .bind(input.sender)
        .bind(&preview_enc)
        .bind(input.occurred_at)
        .execute(tx.conn())
        .await?;

        let event = MailDelivered {
            kind_type: TYPE_MAIL_DELIVERED.to_owned(),
            event_id: Uuid::now_v7().to_string(),
            org_id: org_text,
            occurred_at: now_iso(),
            mail_id: mail_id.to_string(),
            sender_id: input.sender.to_string(),
            members: vec![input.sender.to_string(), input.assignee.to_string()],
        };
        insert_outbox(&mut tx, &mail_id.to_string(), &event).await?;
        tx.commit().await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_runes_adds_an_ellipsis_only_when_cut() {
        assert_eq!(truncate_runes("abc", 3), "abc");
        assert_eq!(truncate_runes("abcd", 3), "abc…");
        assert_eq!(truncate_runes("ééé", 2), "éé…");
    }

    #[test]
    fn preview_joins_subject_and_body() {
        assert_eq!(mail_preview("  Hi ", "a\n b"), "Hi — a b");
        assert_eq!(mail_preview("", ""), "(no subject)");
        assert!(mail_preview("s", &"x ".repeat(200)).chars().count() <= 141);
    }

    #[test]
    fn assignment_texts_match_the_go_templates() {
        assert_eq!(
            task_assignment_subject("ann", "", "Ship"),
            "BlissWork: ann assigned you a task — Ship"
        );
        assert_eq!(
            task_assignment_subject("", "general", "Ship"),
            "BlissWork: New task assigned to general — Ship"
        );
        assert_eq!(
            task_assignment_body("ann", "", "Ship", "now"),
            "ann assigned you a task:\n\nShip\n\nnow"
        );
        assert_eq!(
            task_assignment_body("", "gen", "T", ""),
            "A teammate assigned a task to #gen:\n\nT"
        );
    }
}
