//! LiveKit, slice (d): the parts that need only HMAC-SHA256 and HTTP, ported from `internal/livekit/token.go`, `rooms.go` and the webhook
//! verification of `egress.go`:
//! * `mint`: the room access token (HS256 JWT, `iss` = API key, `sub` = user id, 15 min, video grant);
//! * `delete_room`: Twirp `livekit.RoomService/DeleteRoom` with a short-lived management token (HS256, `video.roomCreate`);
//! * `parse_room_webhook`: verify the `Authorization` JWT of an SFU webhook (HS256, issuer = API key, 2 min skew, `sha256` claim = SHA-256 of
//!   the body, base64 in any of the four Go encodings) and decode the participant/room events.
//!
//! NOT ported: Egress recording (`livekit/egress.go` `Recorder`): `RECORDINGS_ENABLED` is refused at boot.
//!
//! The API secret is a credential: it is held in this struct only, never logged, never in `Debug`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::config::LiveKitConfig;
use crate::slog;
use crate::store::star_history::{base64url_decode, base64url_encode};

type HmacSha256 = Hmac<Sha256>;

/// `DefaultTTL`.
pub const DEFAULT_TTL_SECONDS: i64 = 15 * 60;
const ROOM_API_TIMEOUT: Duration = Duration::from_secs(5);
/// `webhookLeeway`.
const WEBHOOK_LEEWAY_SECONDS: i64 = 120;

pub const EVENT_PARTICIPANT_JOINED: &str = "participant_joined";
pub const EVENT_PARTICIPANT_LEFT: &str = "participant_left";
pub const EVENT_ROOM_FINISHED: &str = "room_finished";

/// `Grant`.
#[derive(Debug, Clone, Default)]
pub struct Grant {
    pub room: String,
    pub identity: String,
    pub name: String,
    pub can_publish: bool,
    pub can_share_screen: bool,
    pub room_admin: bool,
}

/// `RoomEvent`; an empty `event` means "valid webhook, nothing for the calls domain".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomEvent {
    pub event: String,
    pub room: String,
    pub identity: String,
    pub sid: String,
    /// The webhook's `createdAt` (unix seconds) - when the SFU says the event HAPPENED. Delivery is at-least-once and unordered, so
    /// this, not arrival time, is what tells a stale join from a current one (`Store::mark_joined_from_sfu_at`). `None` when absent.
    pub at: Option<i64>,
}

/// One connection the SFU reports in a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomParticipant {
    /// The BlissWork user id.
    pub identity: String,
    pub sid: String,
    /// LiveKit's own: JOINING, JOINED, ACTIVE or DISCONNECTED.
    pub state: String,
}

impl RoomParticipant {
    /// Whether the SFU still counts this connection as in the room.
    pub fn connected(&self) -> bool {
        !self.identity.is_empty()
            && (self.state.eq_ignore_ascii_case("JOINING")
                || self.state.eq_ignore_ascii_case("JOINED")
                || self.state.eq_ignore_ascii_case("ACTIVE"))
    }

    pub fn known_state(&self) -> bool {
        self.state.eq_ignore_ascii_case("JOINING")
            || self.state.eq_ignore_ascii_case("JOINED")
            || self.state.eq_ignore_ascii_case("ACTIVE")
            || self.state.eq_ignore_ascii_case("DISCONNECTED")
    }
}

/// The part of the SFU the reconciler needs; implemented by [`LiveKit`] and by fakes in tests.
#[allow(async_fn_in_trait)]
pub trait ParticipantLister {
    async fn list_participants(&self, room: &str) -> Result<Vec<RoomParticipant>, String>;
}

impl ParticipantLister for LiveKit {
    async fn list_participants(&self, room: &str) -> Result<Vec<RoomParticipant>, String> {
        LiveKit::list_participants(self, room).await
    }
}

/// `ParticipantInfo.State` arrives as an enum name ("ACTIVE") or, from a numeric sender, an integer (3 = DISCONNECTED).
fn participant_state(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(name)) => name.to_ascii_uppercase(),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(0) => "JOINING",
            Some(1) => "JOINED",
            Some(2) => "ACTIVE",
            Some(3) => "DISCONNECTED",
            _ => "",
        }
        .to_owned(),
        _ => String::new(),
    }
}

/// Parses a `ListParticipants` response body. A body that is not a JSON object is an error, never an empty room.
pub fn parse_participants(body: &str) -> Result<Vec<RoomParticipant>, String> {
    let value: Value = serde_json::from_str(body)
        .map_err(|error| format!("livekit: ListParticipants: body: {error}"))?;
    let Some(object) = value.as_object() else {
        return Err("livekit: ListParticipants: body: not an object".to_owned());
    };
    let list = match object.get("participants") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => {
            return Err("livekit: ListParticipants: body: participants is not a list".to_owned());
        }
    };
    let mut participants = Vec::with_capacity(list.len());
    for p in list {
        let participant = RoomParticipant {
            identity: p
                .get("identity")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            sid: p
                .get("sid")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            state: participant_state(p.get("state")),
        };
        if !participant.known_state() {
            return Err(format!(
                "livekit: ListParticipants: unknown participant state {:?}",
                participant.state
            ));
        }
        participants.push(participant);
    }
    Ok(participants)
}

#[derive(Clone)]
pub struct LiveKit {
    api_key: String,
    api_secret: String,
    url: String,
    api_url: String,
    http: reqwest::Client,
}

fn sign_jwt(secret: &str, claims: &Value) -> Result<String, String> {
    let header = base64url_encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = base64url_encode(claims.to_string().as_bytes());
    let signing_input = format!("{header}.{payload}");
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|error| format!("livekit: sign token: {error}"))?;
    mac.update(signing_input.as_bytes());
    Ok(format!(
        "{signing_input}.{}",
        base64url_encode(&mac.finalize().into_bytes())
    ))
}

/// `publishSources`.
fn publish_sources(grant: &Grant) -> Vec<&'static str> {
    if !grant.can_publish {
        return Vec::new();
    }
    let mut sources = vec!["camera", "microphone"];
    if grant.can_share_screen {
        sources.extend(["screen_share", "screen_share_audio"]);
    }
    sources
}

/// `httpBase`: `wss://` -> `https://`, `ws://` -> `http://`, `http(s)://` as is, anything else unusable.
pub fn http_base(ws_url: &str) -> String {
    if let Some(rest) = ws_url.strip_prefix("wss://") {
        format!("https://{rest}")
    } else if let Some(rest) = ws_url.strip_prefix("ws://") {
        format!("http://{rest}")
    } else if ws_url.starts_with("http://") || ws_url.starts_with("https://") {
        ws_url.to_owned()
    } else {
        String::new()
    }
}

/// `decodeB64`: standard or URL alphabet, padded or not.
fn decode_any_base64(text: &str) -> Option<Vec<u8>> {
    let url_alphabet: String = text
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            other => other,
        })
        .collect();
    base64url_decode(&url_alphabet)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WebhookBody {
    event: Option<String>,
    /// unix SECONDS: protojson emits a quoted int64, a hand-rolled sender may emit a bare number - both are accepted.
    #[serde(alias = "created_at")]
    #[serde(rename = "createdAt")]
    created_at: Option<Value>,
    room: Option<WebhookRoom>,
    participant: Option<WebhookParticipant>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct WebhookRoom {
    name: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct WebhookParticipant {
    identity: Option<String>,
    sid: Option<String>,
}

impl LiveKit {
    /// `livekit.New`: `None` when nothing is configured (the zero Minter); the all-or-none and 32-character rules are enforced by
    /// `Config::from_env`, repeated here so the type cannot be built wrongly.
    pub fn new(config: &LiveKitConfig) -> Result<Option<Self>, String> {
        if config.api_key.is_empty() && config.api_secret.is_empty() && config.url.is_empty() {
            return Ok(None);
        }
        if config.api_key.is_empty() || config.api_secret.is_empty() || config.url.is_empty() {
            return Err(
                "livekit: set all of LIVEKIT_API_KEY, LIVEKIT_API_SECRET and LIVEKIT_URL, or none"
                    .to_owned(),
            );
        }
        if config.api_secret.len() < 32 {
            return Err("livekit: LIVEKIT_API_SECRET must be at least 32 characters".to_owned());
        }
        let http = reqwest::Client::builder()
            .timeout(ROOM_API_TIMEOUT)
            .build()
            .map_err(|error| format!("livekit client: {error}"))?;
        Ok(Some(Self {
            api_key: config.api_key.clone(),
            api_secret: config.api_secret.clone(),
            url: config.url.clone(),
            api_url: config.api_url.trim_end_matches('/').to_owned(),
            http,
        }))
    }

    /// The public `wss://` endpoint the browser dials.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `Mint`: `(token, exp_unix)`.
    pub fn mint(&self, grant: &Grant, now_unix: i64) -> Result<(String, i64), String> {
        if grant.room.is_empty() || grant.identity.is_empty() {
            return Err("livekit: room and identity are required".to_owned());
        }
        let exp = now_unix + DEFAULT_TTL_SECONDS;
        let mut video = json!({
            "room": grant.room,
            "roomJoin": true,
            "canPublish": grant.can_publish,
            "canSubscribe": true,
            "canPublishData": grant.can_publish,
        });
        if grant.room_admin {
            video["roomAdmin"] = json!(true);
        }
        let sources = publish_sources(grant);
        if !sources.is_empty() {
            video["canPublishSources"] = json!(sources);
        }
        let claims = json!({
            "iss": self.api_key,
            "sub": grant.identity,
            "iat": now_unix,
            "nbf": now_unix,
            "exp": exp,
            "name": grant.name,
            "video": video,
        });
        Ok((sign_jwt(&self.api_secret, &claims)?, exp))
    }

    /// `roomManagementToken`.
    fn room_management_token(&self, now_unix: i64) -> Result<String, String> {
        let claims = json!({
            "iss": self.api_key,
            "sub": self.api_key,
            "iat": now_unix,
            "nbf": now_unix,
            "exp": now_unix + ROOM_API_TIMEOUT.as_secs() as i64 + 60,
            "video": { "roomCreate": true },
        });
        sign_jwt(&self.api_secret, &claims)
    }

    /// `DeleteRoom`: closes the SFU room (kicks everyone). A room that is already gone is not an error the caller can act on.
    pub async fn delete_room(&self, room: &str) -> Result<(), String> {
        if room.trim().is_empty() {
            return Err("livekit: DeleteRoom: empty room name".to_owned());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let token = self.room_management_token(now)?;
        let base = if self.api_url.is_empty() {
            http_base(&self.url)
        } else {
            self.api_url.clone()
        };
        if base.is_empty() {
            return Err("livekit is not configured".to_owned());
        }
        let response = self
            .http
            .post(format!(
                "{}/twirp/livekit.RoomService/DeleteRoom",
                base.trim_end_matches('/')
            ))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(json!({ "room": room }).to_string())
            .send()
            .await
            .map_err(|error| format!("livekit: DeleteRoom: {}", error.without_url()))?;
        let status = response.status();
        if status.as_u16() != 200 {
            let body = response.text().await.unwrap_or_default();
            return Err(format!(
                "livekit: DeleteRoom: {status}: {}",
                body.trim().chars().take(512).collect::<String>()
            ));
        }
        Ok(())
    }

    /// `ListParticipants`: who the SFU says is in a room right now.
    ///
    /// A different grant from `DeleteRoom`: livekit-server v1.13.5 answers this only to `roomAdmin` scoped to ONE room (`roomCreate`
    /// alone -> 401; `roomAdmin` without a room -> 401; verified against the pinned image). It is also the narrower token: it can read
    /// this one call's roster and nothing else. An unknown room is not an error (the SFU answers 200 with nobody in it). EVERY other
    /// failure - transport, status, malformed body - is an `Err`, which the caller must read as "unknown", never as "nobody is here".
    pub async fn list_participants(&self, room: &str) -> Result<Vec<RoomParticipant>, String> {
        if room.trim().is_empty() {
            return Err("livekit: ListParticipants: empty room name".to_owned());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let claims = json!({
            "iss": self.api_key,
            "sub": self.api_key,
            "iat": now,
            "nbf": now,
            "exp": now + ROOM_API_TIMEOUT.as_secs() as i64 + 60,
            "video": { "roomAdmin": true, "room": room },
        });
        let token = sign_jwt(&self.api_secret, &claims)?;
        let base = if self.api_url.is_empty() {
            http_base(&self.url)
        } else {
            self.api_url.clone()
        };
        if base.is_empty() {
            return Err("livekit is not configured".to_owned());
        }
        let response = self
            .http
            .post(format!(
                "{}/twirp/livekit.RoomService/ListParticipants",
                base.trim_end_matches('/')
            ))
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(json!({ "room": room }).to_string())
            .send()
            .await
            .map_err(|error| format!("livekit: ListParticipants: {}", error.without_url()))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| format!("livekit: ListParticipants: body: {}", error.without_url()))?;
        if status.as_u16() != 200 {
            return Err(format!(
                "livekit: ListParticipants: {status}: {}",
                body.trim().chars().take(512).collect::<String>()
            ));
        }
        parse_participants(&body)
    }

    /// `closeRoom`: best effort, errors logged (the call is already over).
    pub async fn close_room(&self, call: Uuid) {
        if let Err(error) = self.delete_room(&call.to_string()).await {
            slog::error(
                "could not close the room after ending the call",
                &[("call_id", json!(call.to_string())), ("err", json!(error))],
            );
        }
    }

    /// `verifyWebhook`.
    fn verify_webhook(&self, auth_header: &str, body: &[u8], now_unix: i64) -> Result<(), String> {
        let trimmed = auth_header.trim();
        let raw = trimmed.strip_prefix("Bearer").unwrap_or(trimmed).trim();
        if raw.is_empty() {
            return Err("livekit: webhook is not signed".to_owned());
        }
        let bad = |why: &str| format!("livekit: webhook token: {why}");
        let parts: Vec<&str> = raw.split('.').collect();
        let [header, payload, signature] = parts.as_slice() else {
            return Err(bad("malformed"));
        };
        let header_json: Value = base64url_decode(header)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| bad("bad header"))?;
        if header_json.get("alg").and_then(Value::as_str) != Some("HS256") {
            return Err(bad("unsupported algorithm"));
        }
        let mut mac =
            HmacSha256::new_from_slice(self.api_secret.as_bytes()).map_err(|_| bad("bad key"))?;
        mac.update(format!("{header}.{payload}").as_bytes());
        let given = base64url_decode(signature).ok_or_else(|| bad("bad signature encoding"))?;
        mac.verify_slice(&given)
            .map_err(|_| bad("signature mismatch"))?;
        let claims: Value = base64url_decode(payload)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| bad("bad claims"))?;
        if claims.get("iss").and_then(Value::as_str) != Some(self.api_key.as_str()) {
            return Err(bad("issuer mismatch"));
        }
        let number = |name: &str| claims.get(name).and_then(Value::as_f64);
        if number("exp").is_some_and(|exp| (now_unix as f64) > exp + WEBHOOK_LEEWAY_SECONDS as f64)
        {
            return Err(bad("token is expired"));
        }
        if number("nbf").is_some_and(|nbf| (now_unix as f64) < nbf - WEBHOOK_LEEWAY_SECONDS as f64)
        {
            return Err(bad("token is not yet valid"));
        }
        if number("iat").is_some_and(|iat| (now_unix as f64) < iat - WEBHOOK_LEEWAY_SECONDS as f64)
        {
            return Err(bad("token issued in the future"));
        }
        let want = claims.get("sha256").and_then(Value::as_str).unwrap_or("");
        if want.is_empty() {
            return Err("livekit: webhook token carries no body hash".to_owned());
        }
        let want_raw = decode_any_base64(want)
            .ok_or_else(|| "livekit: webhook body does not match its signature".to_owned())?;
        if !constant_time_eq(&want_raw, &Sha256::digest(body)) {
            return Err("livekit: webhook body does not match its signature".to_owned());
        }
        Ok(())
    }

    /// `ParseRoomWebhook`: `Ok(RoomEvent::default())` for a valid webhook that is not a participant/room event of this domain.
    pub fn parse_room_webhook(
        &self,
        auth_header: &str,
        body: &[u8],
        now_unix: i64,
    ) -> Result<RoomEvent, String> {
        self.verify_webhook(auth_header, body, now_unix)?;
        let parsed: WebhookBody = serde_json::from_slice(body)
            .map_err(|error| format!("livekit: webhook body: {error}"))?;
        let event = parsed.event.unwrap_or_default();
        if event != EVENT_PARTICIPANT_JOINED
            && event != EVENT_PARTICIPANT_LEFT
            && event != EVENT_ROOM_FINISHED
        {
            return Ok(RoomEvent::default());
        }
        let room = parsed.room.and_then(|r| r.name).unwrap_or_default();
        let (identity, sid) = match parsed.participant {
            Some(p) => (p.identity.unwrap_or_default(), p.sid.unwrap_or_default()),
            None => (String::new(), String::new()),
        };
        let participant_event =
            event == EVENT_PARTICIPANT_JOINED || event == EVENT_PARTICIPANT_LEFT;
        if room.is_empty() || (participant_event && identity.is_empty()) {
            return Ok(RoomEvent::default());
        }
        let at = parsed.created_at.and_then(|value| match value {
            Value::Number(n) => n.as_i64(),
            Value::String(text) => text.trim().parse::<i64>().ok(),
            _ => None,
        });
        Ok(RoomEvent {
            event,
            room,
            identity,
            sid,
            at: at.filter(|secs| *secs > 0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client() -> LiveKit {
        LiveKit::new(&LiveKitConfig {
            api_key: "key".into(),
            api_secret: "s".repeat(32),
            url: "wss://sfu.example".into(),
            api_url: String::new(),
        })
        .unwrap()
        .unwrap()
    }

    fn webhook(lk: &LiveKit, body: &[u8], now: i64, exp_offset: i64) -> String {
        let hash = base64url_encode(&Sha256::digest(body));
        let claims = json!({ "iss": lk.api_key, "iat": now, "nbf": now, "exp": now + exp_offset, "sha256": hash });
        format!("Bearer {}", sign_jwt(&lk.api_secret, &claims).unwrap())
    }

    const REAL_WEBHOOKS: &str = include_str!("../tests/fixtures/real_webhooks.jsonl");
    const REAL_LIST_TWO: &str = include_str!("../tests/fixtures/real_list_participants_two.json");
    const REAL_LIST_EMPTY: &str =
        include_str!("../tests/fixtures/real_list_participants_empty.json");

    /// Payloads captured from a real livekit-server v1.13.5 with real SDK participants (see the Go side's testdata/README.md): the
    /// formats the lifecycle fix depends on, no longer assumed.
    #[test]
    fn real_webhooks_parse_with_the_event_time_and_session() {
        let lk = client();
        let mut kinds = Vec::new();
        let mut events = Vec::new();
        for line in REAL_WEBHOOKS.lines().filter(|l| !l.trim().is_empty()) {
            let header = webhook(&lk, line.as_bytes(), 5000, 600);
            let event = lk
                .parse_room_webhook(&header, line.as_bytes(), 5000)
                .expect("a real webhook was rejected");
            kinds.push(if event.event.is_empty() {
                "(ignored)".to_owned()
            } else {
                event.event.clone()
            });
            if !event.event.is_empty() {
                assert_eq!(event.room, "probe-room-1");
                assert!(
                    event.at.is_some(),
                    "{}: the real createdAt (a quoted int64) was not read",
                    event.event
                );
            }
            if event.event == EVENT_PARTICIPANT_JOINED || event.event == EVENT_PARTICIPANT_LEFT {
                assert!(
                    !event.identity.is_empty() && !event.sid.is_empty(),
                    "{event:?}"
                );
            }
            events.push(event);
        }
        assert_eq!(
            kinds,
            [
                "(ignored)",
                "participant_joined",
                "participant_joined",
                "participant_left",
                "participant_joined",
                "participant_left",
                "participant_left",
                "room_finished"
            ]
        );
        // The race the whole fix exists for: on a refresh reconnect the OLD session's departure arrives BEFORE the NEW session's join,
        // with a different sid, and the join is not older.
        let (left, joined) = (&events[3], &events[4]);
        assert_eq!(left.identity, joined.identity);
        assert_ne!(left.sid, joined.sid, "a reconnect must get a NEW sid");
        assert!(joined.at >= left.at, "the join is older than the departure");
    }

    #[test]
    fn real_list_participants_and_the_empty_room() {
        let two = parse_participants(REAL_LIST_TWO).unwrap();
        assert_eq!(two.len(), 2);
        for p in &two {
            assert!(
                p.connected() && p.state == "ACTIVE" && !p.identity.is_empty() && !p.sid.is_empty(),
                "{p:?}"
            );
        }
        assert_eq!(
            parse_participants(REAL_LIST_EMPTY).unwrap(),
            Vec::new(),
            "a finished room is an empty list, not an error"
        );
    }

    #[test]
    fn participants_parse_names_numbers_and_missing_state() {
        let body = r#"{"participants":[
            {"identity":"u1","sid":"PA_1","state":"ACTIVE"},
            {"identity":"u2","sid":"PA_2","state":"JOINING"},
            {"identity":"u3","sid":"PA_3","state":"DISCONNECTED"},
            {"identity":"u4","sid":"PA_4","state":2},
            {"identity":"u5","sid":"PA_5","state":3},
            {"identity":"","sid":"PA_6","state":"ACTIVE"}]}"#;
        let got = parse_participants(body).unwrap();
        let connected: Vec<(&str, bool)> = got
            .iter()
            .map(|p| (p.identity.as_str(), p.connected()))
            .collect();
        assert_eq!(
            connected,
            [
                ("u1", true),
                ("u2", true),
                ("u3", false),
                ("u4", true),
                ("u5", false),
                ("", false)
            ]
        );
        assert!(
            parse_participants(r#"{"participants":[{"identity":"u6","state":"FUTURE_STATE"}]}"#)
                .is_err()
        );
        assert!(parse_participants(r#"{"participants":[{"identity":"u6"}]}"#).is_err());
    }

    /// An unknown room is the truth (nobody here), but every malformed answer is an ERROR: the caller reads an error as "unknown"
    /// and does nothing, an empty list as "empty".
    #[test]
    fn an_empty_room_is_not_a_failure_and_a_failure_is_not_an_empty_room() {
        assert_eq!(parse_participants("{}").unwrap(), Vec::new());
        assert_eq!(
            parse_participants(r#"{"participants":null}"#).unwrap(),
            Vec::new()
        );
        assert!(parse_participants("not json").is_err());
        assert!(parse_participants("[]").is_err());
        assert!(parse_participants("<html>bad gateway</html>").is_err());
        assert!(parse_participants(r#"{"participants":"x"}"#).is_err());
    }

    #[test]
    fn unconfigured_and_partial_configs() {
        assert!(LiveKit::new(&LiveKitConfig::default()).unwrap().is_none());
        let partial = LiveKitConfig {
            api_key: "k".into(),
            ..LiveKitConfig::default()
        };
        assert!(LiveKit::new(&partial).is_err());
        let short = LiveKitConfig {
            api_key: "k".into(),
            api_secret: "short".into(),
            url: "u".into(),
            api_url: String::new(),
        };
        assert!(LiveKit::new(&short).is_err());
    }

    #[test]
    fn minted_token_carries_the_grant() {
        let lk = client();
        let (token, exp) = lk
            .mint(
                &Grant {
                    room: "r".into(),
                    identity: "u".into(),
                    name: "N".into(),
                    can_publish: true,
                    can_share_screen: true,
                    room_admin: true,
                },
                1000,
            )
            .unwrap();
        assert_eq!(exp, 1000 + 900);
        let payload: Value =
            serde_json::from_slice(&base64url_decode(token.split('.').nth(1).unwrap()).unwrap())
                .unwrap();
        assert_eq!(payload["iss"], "key");
        assert_eq!(payload["sub"], "u");
        assert_eq!(payload["video"]["roomAdmin"], true);
        assert_eq!(
            payload["video"]["canPublishSources"],
            json!(["camera", "microphone", "screen_share", "screen_share_audio"])
        );
        // the signature verifies with the secret
        let mut parts = token.rsplitn(2, '.');
        let signature = base64url_decode(parts.next().unwrap()).unwrap();
        let mut mac = HmacSha256::new_from_slice(lk.api_secret.as_bytes()).unwrap();
        mac.update(parts.next().unwrap().as_bytes());
        assert!(mac.verify_slice(&signature).is_ok());
        assert!(lk.mint(&Grant::default(), 1).is_err());
        let (viewer, _) = lk
            .mint(
                &Grant {
                    room: "r".into(),
                    identity: "u".into(),
                    ..Grant::default()
                },
                1000,
            )
            .unwrap();
        let viewer_payload: Value =
            serde_json::from_slice(&base64url_decode(viewer.split('.').nth(1).unwrap()).unwrap())
                .unwrap();
        assert!(
            viewer_payload["video"].get("canPublishSources").is_none()
                && viewer_payload["video"].get("roomAdmin").is_none()
        );
    }

    #[test]
    fn webhook_round_trip_and_rejections() {
        let lk = client();
        let body = br#"{"event":"participant_left","room":{"name":"call"},"participant":{"identity":"user","sid":"PA_1"}}"#;
        let header = webhook(&lk, body, 5000, 600);
        let event = lk.parse_room_webhook(&header, body, 5000).unwrap();
        assert_eq!(
            event,
            RoomEvent {
                event: "participant_left".into(),
                room: "call".into(),
                identity: "user".into(),
                sid: "PA_1".into(),
                at: None
            }
        );
        // `createdAt` is unix seconds: protojson emits a quoted int64, a hand-rolled sender a bare number; both are read.
        for (raw, want) in [
            (r#""createdAt":"1795668485""#, Some(1_795_668_485)),
            (r#""createdAt":1795668485"#, Some(1_795_668_485)),
            (r#""created_at":"1795668485""#, Some(1_795_668_485)),
            (r#""createdAt":"not-a-number""#, None),
            (r#""createdAt":0"#, None),
        ] {
            let timed = format!(
                r#"{{"event":"participant_joined",{raw},"room":{{"name":"call"}},"participant":{{"identity":"user","sid":"PA_2"}}}}"#
            );
            let header = webhook(&lk, timed.as_bytes(), 5000, 600);
            let event = lk
                .parse_room_webhook(&header, timed.as_bytes(), 5000)
                .unwrap();
            assert_eq!(event.at, want, "{raw}");
        }
        // tampered body, no header, expired token, wrong key
        assert!(lk.parse_room_webhook(&header, b"{}", 5000).is_err());
        assert!(lk.parse_room_webhook("", body, 5000).is_err());
        assert!(
            lk.parse_room_webhook(&header, body, 5000 + 600 + 121)
                .is_err()
        );
        let other = LiveKit::new(&LiveKitConfig {
            api_key: "key".into(),
            api_secret: "t".repeat(32),
            url: "u".into(),
            api_url: String::new(),
        })
        .unwrap()
        .unwrap();
        assert!(other.parse_room_webhook(&header, body, 5000).is_err());
    }

    #[test]
    fn irrelevant_events_are_empty() {
        let lk = client();
        let body = br#"{"event":"track_published","room":{"name":"call"}}"#;
        let header = webhook(&lk, body, 1, 600);
        assert_eq!(
            lk.parse_room_webhook(&header, body, 1).unwrap(),
            RoomEvent::default()
        );
        let no_identity =
            br#"{"event":"participant_joined","room":{"name":"call"},"participant":{}}"#;
        let header = webhook(&lk, no_identity, 1, 600);
        assert_eq!(
            lk.parse_room_webhook(&header, no_identity, 1).unwrap(),
            RoomEvent::default()
        );
    }

    #[test]
    fn base64_in_any_go_encoding() {
        let bytes = [0xfbu8, 0xff, 0xfe, 0x01];
        assert_eq!(decode_any_base64("+//+AQ=="), Some(bytes.to_vec()));
        assert_eq!(decode_any_base64("-__-AQ"), Some(bytes.to_vec()));
    }

    #[test]
    fn http_base_maps_schemes() {
        assert_eq!(http_base("wss://a"), "https://a");
        assert_eq!(http_base("ws://a"), "http://a");
        assert_eq!(http_base("https://a"), "https://a");
        assert_eq!(http_base("a"), "");
    }
}
