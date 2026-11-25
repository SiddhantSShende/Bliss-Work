//! The persistence layer (`internal/store`). `Store` owns the tenant-scoped database handle, the at-rest cryptor
//! (BW2-03 boundary) and the optional Redis read cache for projected user names.
//!
//! Every org-scoped operation runs in a `bliss_db::Tx` begun with `Tenant::new(org)` (first statement
//! `set_config('app.org_id', ..., true)`, the legacy `setOrgGUC`), so FORCE RLS applies exactly as in Go. The
//! `System` scope (`app.bypass_rls`) is used only where the Go code uses `setBypassGUC`/`withBypass`: internal
//! service-to-service paths that resolve the org from the row (delivery acks, hydrate) and the cross-org consumers.
//!
//! STATUS: written without a compiler; never compiled or executed.

pub mod attachments;
pub mod backfill;
pub mod call_stints;
pub mod call_transcript;
pub mod calls;
pub mod calls_invites;
pub mod calls_meetings;
pub mod calls_sweep;
pub mod calls_write;
pub mod channel_actions;
pub mod channel_moderation;
pub mod channel_reads;
pub mod channel_receipts;
pub mod channels;
pub mod delivery;
pub mod dm;
pub mod dm_reads;
pub mod forwards;
pub mod inbox;
pub mod keys;
pub mod mail;
pub mod mail_ops;
pub mod message_actions;
pub mod purge;
pub mod star_history;
pub mod threads;
pub mod users;

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use bliss_db::{Db, OrgId, Tenant, Tx, UserId};
use bliss_redis::Redis;
use uuid::Uuid;

use crate::apierror::StoreError;
use crate::crypto_boundary::MessagingCryptor;

pub const PREVIEW_LEN: usize = 80;
/// `readcache.UserTTL`: 10 minutes, a backstop; the auth consumer invalidates on `user.created`.
pub const USER_CACHE_TTL_SECONDS: u64 = 600;
/// The sentinel between a readable prefix and a JSON envelope in a structured body (U+001F).
pub const ENVELOPE_SENTINEL: char = '\u{1f}';

pub const KIND_TEXT: &str = "text";
pub const KIND_CALL_MISSED: &str = "call_missed";
pub const KIND_SCREENSHOT_ATTEMPT: &str = "screenshot_attempt";
pub const KIND_ATTACHMENT_OPENED: &str = "attachment_opened";
pub const KIND_ATTACHMENT_DOWNLOADED: &str = "attachment_downloaded";
pub const KIND_CHANNEL_CREATED: &str = "channel_created";
pub const KIND_CHANNEL_MEMBER_ADDED: &str = "channel_member_added";
pub const KIND_CHANNEL_MEMBER_REMOVED: &str = "channel_member_removed";
pub const KIND_CHANNEL_MEMBER_LEFT: &str = "channel_member_left";
/// A WhatsApp hand-off pill (never client-selectable).
pub const KIND_FORWARD_EXTERNAL: &str = "forward_external";
/// Posted into a LOCKED channel when one of its messages is forwarded elsewhere (never client-selectable).
pub const KIND_CHANNEL_FORWARD_NOTICE: &str = "channel_forward_notice";
/// The one ACTIVE external-forward destination (`PlatformWhatsApp`).
pub const PLATFORM_WHATSAPP: &str = "whatsapp";

pub const ROLE_OWNER: &str = "owner";
pub const ROLE_MEMBER: &str = "member";

pub const THREAD_ORIGIN_CHAT: &str = "chat";
pub const THREAD_ORIGIN_MAIL: &str = "mail";

/// `ValidMessageKind`: the kinds a client may trigger (`clientMessageKinds`).
pub fn valid_message_kind(kind: &str) -> bool {
    matches!(
        kind,
        KIND_TEXT
            | KIND_CALL_MISSED
            | KIND_SCREENSHOT_ATTEMPT
            | KIND_ATTACHMENT_OPENED
            | KIND_ATTACHMENT_DOWNLOADED
    )
}

/// `ValidThreadOrigin`.
pub fn valid_thread_origin(origin: &str) -> bool {
    origin == THREAD_ORIGIN_CHAT || origin == THREAD_ORIGIN_MAIL
}

#[derive(Clone)]
pub struct Store {
    pub db: Db,
    pub cryptor: Arc<MessagingCryptor>,
    pub cache: Option<Arc<Redis>>,
    /// The time-zone boundary of meeting recurrence (owner decision D-T1 open: unconfigured = recurring meetings answer 501).
    pub zones: Arc<dyn crate::recurrence::TimeZoneResolver>,
}

impl Store {
    pub fn new(db: Db, cryptor: Arc<MessagingCryptor>, cache: Option<Arc<Redis>>) -> Self {
        Self {
            db,
            cryptor,
            cache,
            zones: Arc::new(crate::recurrence::UnconfiguredResolver),
        }
    }

    /// Install a real time-zone resolver (the one line `main.rs` needs once the owner decides).
    pub fn with_time_zones(mut self, zones: Arc<dyn crate::recurrence::TimeZoneResolver>) -> Self {
        self.zones = zones;
        self
    }

    /// `pool.Begin` + `setOrgGUC`.
    pub async fn begin_org(&self, org: Uuid) -> Result<Tx, StoreError> {
        Ok(self.db.begin(Tenant::new(OrgId::new(org))).await?)
    }

    /// `withCaller`: org AND caller GUCs (`app.org_id`, `app.user_id`), for the call tables whose RLS keys on the participant.
    pub async fn begin_caller(&self, org: Uuid, caller: Uuid) -> Result<Tx, StoreError> {
        Ok(self
            .db
            .begin(Tenant::new(OrgId::new(org)).with_caller(UserId::new(caller)))
            .await?)
    }

    /// `pool.Begin` + `setBypassGUC` (trusted internal/cross-org paths only).
    pub async fn begin_bypass(&self) -> Result<Tx, StoreError> {
        Ok(self
            .db
            .begin_system(bliss_db::system::SystemPurpose::CrossOrgWorker)
            .await?)
    }
}

/// `RetryOnSerializationFailure(ctx, 3, fn)`: SQLSTATE 40001 / 40P01 are retried with 25-75 ms jitter plus
/// `attempt * 25` ms; anything else returns at once.
pub async fn retry<T, F, Fut>(mut attempt_fn: F) -> Result<T, StoreError>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, StoreError>>,
{
    let mut last: Option<StoreError> = None;
    for attempt in 0..3u64 {
        if attempt > 0 {
            let jitter = (Uuid::new_v4().as_u128() % 50) as u64;
            tokio::time::sleep(Duration::from_millis(25 + jitter + attempt * 25)).await;
        }
        match attempt_fn().await {
            Ok(value) => return Ok(value),
            Err(error) if error.is_serialization_failure() => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| StoreError::Internal("retry exhausted".to_owned())))
}

/// `orderedPair`: lexicographic order of the CANONICAL text form (Go compares the strings; canonical lowercase
/// hyphenated UUID text sorts like the bytes).
pub fn ordered_pair(a: Uuid, b: Uuid) -> (Uuid, Uuid) {
    if a.to_string() < b.to_string() {
        (a, b)
    } else {
        (b, a)
    }
}

/// `truncatePreview`: readable prefix only, one line, at most 80 BYTES cut on a rune boundary.
pub fn truncate_preview(body: &str) -> String {
    let body = match body.find(ENVELOPE_SENTINEL) {
        Some(index) => &body[..index],
        None => body,
    };
    let clean = body.replace(['\r', '\n'], " ");
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.len() <= PREVIEW_LEN {
        return clean;
    }
    let mut cut = PREVIEW_LEN;
    while cut > 0 && !clean.is_char_boundary(cut) {
        cut -= 1;
    }
    clean[..cut].to_owned()
}

/// `userDisplayName`.
pub fn user_display_name(display: &str, username: &str) -> String {
    if !display.is_empty() {
        display.to_owned()
    } else if !username.is_empty() {
        username.to_owned()
    } else {
        "Someone".to_owned()
    }
}

/// `screenshotAttemptBody`: authored server-side, never from client text.
pub fn screenshot_attempt_body(display: &str, username: &str) -> String {
    let name = if !display.is_empty() {
        display
    } else if !username.is_empty() {
        username
    } else {
        "Someone"
    };
    format!("{name} tried to take a screenshot")
}

/// `dedupeMembers(must, ids)`: first-seen order, `must` first when non-empty.
pub fn dedupe_members(must: Option<Uuid>, ids: &[Uuid]) -> Vec<Uuid> {
    let mut out: Vec<Uuid> = Vec::with_capacity(ids.len() + 1);
    if let Some(must) = must {
        out.push(must);
    }
    for id in ids {
        if !out.contains(id) {
            out.push(*id);
        }
    }
    out
}

/// `uuid.NewMD5(uuid.Nil, name)`: the deterministic client ids of server-authored channel notices.
pub fn uuid_v3_nil(name: &str) -> Uuid {
    let mut data = vec![0u8; 16];
    data.extend_from_slice(name.as_bytes());
    let mut bytes = md5(&data);
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

/// RFC 1321 MD5. Used ONLY to derive RFC 4122 version-3 UUIDs for idempotent server notices (a legacy id contract,
/// not a security function), because the `uuid` crate's `v3` feature (and an md5 crate) is not in the lock file.
pub fn md5(input: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let table: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();
    let (mut a0, mut b0, mut c0, mut d0) = (
        0x6745_2301u32,
        0xefcd_ab89u32,
        0x98ba_dcfeu32,
        0x1032_5476u32,
    );
    let mut message = input.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((input.len() as u64).wrapping_mul(8)).to_le_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let words: Vec<u32> = chunk
            .as_chunks::<4>()
            .0
            .iter()
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (mut f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            f = f
                .wrapping_add(a)
                .wrapping_add(table[i])
                .wrapping_add(words[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(SHIFTS[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn md5_matches_rfc_1321_vectors() {
        assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            hex(&md5(
                b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"
            )),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn v3_uuid_has_version_and_variant_bits() {
        let id = uuid_v3_nil("channel-created:x");
        let text = id.to_string();
        assert_eq!(&text[14..15], "3");
        assert!(matches!(&text[19..20], "8" | "9" | "a" | "b"));
        assert_eq!(id, uuid_v3_nil("channel-created:x"), "deterministic");
    }

    #[test]
    fn preview_is_one_line_prefix_cut_on_a_rune() {
        assert_eq!(truncate_preview("a\r\nb   c"), "a b c");
        assert_eq!(truncate_preview("hello\u{1f}{\"v\":2}"), "hello");
        let long = "é".repeat(60); // 120 bytes
        let cut = truncate_preview(&long);
        assert!(cut.len() <= 80 && cut.chars().all(|c| c == 'é'));
    }

    #[test]
    fn ordered_pair_is_lexicographic_and_symmetric() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(ordered_pair(a, b), (a, b));
        assert_eq!(ordered_pair(b, a), (a, b));
    }

    #[test]
    fn dedupe_keeps_first_seen_order_with_the_creator_first() {
        let (a, b, c) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(3));
        assert_eq!(dedupe_members(Some(a), &[b, a, c, b]), vec![a, b, c]);
        assert_eq!(dedupe_members(None, &[b, b]), vec![b]);
    }

    #[test]
    fn client_kinds() {
        assert!(valid_message_kind("text") && valid_message_kind("screenshot_attempt"));
        assert!(!valid_message_kind("channel_created") && !valid_message_kind("forward_external"));
    }

    #[test]
    fn display_name_falls_back() {
        assert_eq!(user_display_name("", ""), "Someone");
        assert_eq!(user_display_name("", "u"), "u");
        assert_eq!(
            screenshot_attempt_body("", "u"),
            "u tried to take a screenshot"
        );
    }
}
