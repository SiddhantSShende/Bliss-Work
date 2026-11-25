//! Media helpers (`internal/media/*`) and the blob store (`internal/blob/fs.go`, filesystem backend only).
//!
//! * `Signer`: the download-link grant, `base64url(json{a,o,u,e,k?}) "." base64url(HMAC-SHA256(secret, first part))`,
//!   byte-compatible with the Go signer so links minted by either implementation verify in the other during a rollout.
//!   Verification is constant time and rejects anything malformed or expired. A recording link carries `k:"r"`, an attachment
//!   link has no `k`.
//! * `sniff`: the stored MIME type is decided from the first 512 bytes, NEVER trusted from the client; a reduced port of Go's
//!   `http.DetectContentType` (the inline-servable families and the common archive/binary signatures) plus the same fallbacks
//!   (declared type if it is on the inline list, then the file extension). DIFFERENCE: types Go's full table knows that
//!   this port does not (fonts, executables, ...) are stored as `application/octet-stream`; they are served as octet-stream
//!   either way, only the stored value differs.
//! * `serve_as` / `content_disposition`: only the allow-listed inline types are ever served inline; everything else is an
//!   `application/octet-stream` attachment.
//! * `BlobStore`: content-addressed files `{MEDIA_ROOT}/blobs/{orgId}/{sha[0:2]}/{sha[2:4]}/{sha}`, written to a temp file and
//!   renamed; an identical existing blob is kept (dedup). The org id must be a UUID and the hash 64 lowercase hex before
//!   either becomes a path component.
//! * `parse_multipart`: a minimal `multipart/form-data` reader (no `multer` in the lock, same approach as auth-svc). The whole
//!   body is buffered (capped at `MEDIA_MAX_BYTES` + 64 KiB framing), unlike Go which streams to disk: a 100 MiB upload costs
//!   100 MiB of memory per request here. Recorded as a difference.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::path::PathBuf;

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::store::star_history::{base64url_decode, base64url_encode};

pub const MIN_SECRET_LEN: usize = 32;
pub const KIND_ATTACHMENT: &str = "";
pub const KIND_RECORDING: &str = "r";
pub const MULTIPART_OVERHEAD: usize = 64 << 10;
pub const MAX_FILENAME_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub attachment_id: String,
    pub org_id: String,
    pub user_id: String,
    pub exp_unix: i64,
    pub kind: String,
}

#[derive(Serialize, Deserialize)]
struct Wire {
    a: String,
    o: String,
    u: String,
    e: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    k: String,
}

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct Signer {
    secret: Vec<u8>,
}

impl Signer {
    pub fn new(secret: &str) -> Result<Self, String> {
        if secret.len() < MIN_SECRET_LEN {
            return Err(format!(
                "media: signing secret must be at least {MIN_SECRET_LEN} bytes"
            ));
        }
        Ok(Self {
            secret: secret.as_bytes().to_vec(),
        })
    }

    fn mac(&self, payload: &str) -> Option<HmacSha256> {
        let mut mac = HmacSha256::new_from_slice(&self.secret).ok()?;
        mac.update(payload.as_bytes());
        Some(mac)
    }

    pub fn sign(&self, grant: &Grant) -> String {
        let wire = Wire {
            a: grant.attachment_id.clone(),
            o: grant.org_id.clone(),
            u: grant.user_id.clone(),
            e: grant.exp_unix,
            k: grant.kind.clone(),
        };
        let payload = base64url_encode(serde_json::to_string(&wire).unwrap_or_default().as_bytes());
        let tag = self
            .mac(&payload)
            .map(|mac| mac.finalize().into_bytes().to_vec())
            .unwrap_or_default();
        format!("{payload}.{}", base64url_encode(&tag))
    }

    /// `Verify`: `None` for any failure (the caller answers one generic 403).
    pub fn verify(&self, token: &str, now_unix: i64) -> Option<Grant> {
        let (payload, tag) = token.split_once('.')?;
        if payload.is_empty() || tag.is_empty() {
            return None;
        }
        let got = base64url_decode(tag)?;
        self.mac(payload)?.verify_slice(&got).ok()?;
        let raw = base64url_decode(payload)?;
        let wire: Wire = serde_json::from_slice(&raw).ok()?;
        if wire.a.is_empty() || wire.o.is_empty() || wire.u.is_empty() || now_unix > wire.e {
            return None;
        }
        Some(Grant {
            attachment_id: wire.a,
            org_id: wire.o,
            user_id: wire.u,
            exp_unix: wire.e,
            kind: wire.k,
        })
    }
}

/// Types served inline (everything else is a download).
pub fn is_inline_type(mime: &str) -> bool {
    matches!(
        mime,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "video/mp4"
            | "video/webm"
            | "video/quicktime"
            | "audio/mpeg"
            | "audio/ogg"
            | "audio/wav"
            | "audio/webm"
            | "application/pdf"
            | "text/plain"
    )
}

/// `normalizeType`: media type only, lower-cased, with Go's aliases.
pub fn normalize_type(raw: &str) -> String {
    let base = raw.split(';').next().unwrap_or("").trim().to_lowercase();
    match base.as_str() {
        "audio/wave" | "audio/x-wav" | "audio/vnd.wave" => "audio/wav".to_owned(),
        "application/ogg" => "audio/ogg".to_owned(),
        _ => base,
    }
}

fn mime_from_extension(extension: &str) -> &'static str {
    match extension {
        ".png" => "image/png",
        ".jpg" | ".jpeg" => "image/jpeg",
        ".gif" => "image/gif",
        ".webp" => "image/webp",
        ".avif" => "image/avif",
        ".mp4" | ".m4v" => "video/mp4",
        ".webm" => "video/webm",
        ".mov" => "video/quicktime",
        ".mp3" => "audio/mpeg",
        ".ogg" | ".oga" => "audio/ogg",
        ".wav" => "audio/wav",
        ".pdf" => "application/pdf",
        ".txt" => "text/plain",
        _ => "",
    }
}

/// A reduced `http.DetectContentType` over the first bytes.
fn detect_content_type(head: &[u8]) -> &'static str {
    let starts = |prefix: &[u8]| head.starts_with(prefix);
    if starts(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if starts(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if starts(b"GIF87a") || starts(b"GIF89a") {
        "image/gif"
    } else if starts(b"BM") && head.len() > 14 {
        "image/bmp"
    } else if starts(b"%PDF-") {
        "application/pdf"
    } else if starts(b"OggS\x00") {
        "audio/ogg"
    } else if starts(b"\x1a\x45\xdf\xa3") {
        "video/webm"
    } else if starts(b"ID3")
        || (head.len() > 2 && head[0] == 0xff && head[1] & 0xe0 == 0xe0 && head[1] & 0x06 != 0)
    {
        "audio/mpeg"
    } else if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        "audio/wav"
    } else if starts(b"PK\x03\x04") {
        "application/zip"
    } else if starts(b"\x1f\x8b\x08") {
        "application/x-gzip"
    } else if starts(b"Rar!\x1a\x07") {
        "application/x-rar-compressed"
    } else if starts(b"7z\xbc\xaf\x27\x1c") {
        "application/x-7z-compressed"
    } else if is_text(head) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

/// Go treats data with no "binary data byte" (control bytes other than `\t \n \f \r \x1b`) as `text/plain`.
fn is_text(head: &[u8]) -> bool {
    head.iter().all(|&b| {
        !(b <= 0x08 || b == 0x0b || (0x0e..=0x1a).contains(&b) || (0x1c..=0x1f).contains(&b))
    })
}

fn sniff_extra(head: &[u8]) -> &'static str {
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return "image/webp";
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = String::from_utf8_lossy(&head[8..12]).to_lowercase();
        return match brand.as_str() {
            "avif" | "avis" => "image/avif",
            "heic" | "heix" | "hevc" | "mif1" | "msf1" => "image/heic",
            "qt  " => "video/quicktime",
            _ => "video/mp4",
        };
    }
    ""
}

/// `Sniff(head, declared, filename)`.
pub fn sniff(head: &[u8], declared: &str, filename: &str) -> String {
    let sniffed = detect_content_type(head);
    if sniffed != "application/octet-stream" && sniffed != "text/plain" {
        return sniffed.to_owned();
    }
    let extra = sniff_extra(head);
    if !extra.is_empty() {
        return extra.to_owned();
    }
    let declared = normalize_type(declared);
    if is_inline_type(&declared) {
        return declared;
    }
    if let Some(index) = filename.rfind('.') {
        let by_extension = mime_from_extension(&filename[index..].to_lowercase());
        if is_inline_type(by_extension) {
            return by_extension.to_owned();
        }
    }
    if sniffed == "text/plain" {
        "text/plain".to_owned()
    } else {
        "application/octet-stream".to_owned()
    }
}

/// `ServeAs`: `(content type, inline)`.
pub fn serve_as(stored: &str) -> (String, bool) {
    let normalized = normalize_type(stored);
    if is_inline_type(&normalized) {
        (normalized, true)
    } else {
        ("application/octet-stream".to_owned(), false)
    }
}

/// `SanitizeFilename`: base name only, no control characters, never empty or dots-only, at most 255 bytes.
pub fn sanitize_filename(name: &str) -> String {
    let mut text = name.trim();
    if let Some(index) = text.rfind(['/', '\\']) {
        text = &text[index + 1..];
    }
    let mut cleaned: String = text
        .chars()
        .filter(|c| *c != '\0' && *c != '\u{fffd}' && !c.is_control())
        .collect();
    if cleaned.trim_matches('.').is_empty() {
        cleaned.clear();
    }
    while cleaned.len() > MAX_FILENAME_BYTES {
        cleaned.pop();
    }
    if cleaned.is_empty() {
        "file".to_owned()
    } else {
        cleaned
    }
}

/// `url.PathEscape`.
pub fn path_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'~'
            | b'$'
            | b'&'
            | b'+'
            | b'='
            | b':'
            | b'@' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// `ContentDisposition`: an ASCII-safe `filename` plus the RFC 5987 `filename*`.
pub fn content_disposition(inline: bool, name: &str) -> String {
    let name = sanitize_filename(name);
    let disposition = if inline { "inline" } else { "attachment" };
    let ascii: String = name
        .chars()
        .map(|c| {
            if (c as u32) < 0x20 || (c as u32) > 0x7e || c == '"' || c == '\\' {
                '_'
            } else {
                c
            }
        })
        .collect();
    let ascii = if ascii.trim_matches('_').is_empty() {
        "file".to_owned()
    } else {
        ascii
    };
    format!(
        "{disposition}; filename=\"{ascii}\"; filename*=UTF-8''{}",
        path_escape(&name)
    )
}

/// `ServeHeaders`.
pub fn serve_headers(stored: &str, filename: &str, force_download: bool) -> (String, String) {
    let (content_type, inline) = serve_as(stored);
    (
        content_type,
        content_disposition(inline && !force_download, filename),
    )
}

// ---------------------------------------------------------------------------------------------------------
// blob store (filesystem)
// ---------------------------------------------------------------------------------------------------------

#[derive(Debug, thiserror::Error)]
pub enum BlobError {
    #[error("blob: bad key")]
    BadKey,
    #[error("blob: file exceeds the maximum size")]
    TooLarge,
    #[error("blob: {0}")]
    Io(String),
}

#[derive(Clone)]
pub struct BlobStore {
    root: PathBuf,
}

/// `ValidVariant`: `^v[0-9]{1,3}\.(pdf|json)$`.
pub fn valid_variant(variant: &str) -> bool {
    let Some(rest) = variant.strip_prefix('v') else {
        return false;
    };
    let Some((digits, ext)) = rest.split_once('.') else {
        return false;
    };
    (1..=3).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (ext == "pdf" || ext == "json")
}

fn valid_sha(sha: &str) -> bool {
    sha.len() == 64
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl BlobStore {
    pub fn new(root: &str) -> Self {
        Self {
            root: PathBuf::from(root),
        }
    }

    /// `Open(root)` at boot: create the root and `tmp`, prove it is writable (a read-only mount fails here, not on a user's
    /// first upload).
    pub async fn ensure_ready(&self) -> Result<(), BlobError> {
        tokio::fs::create_dir_all(self.root.join("tmp"))
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        let probe = self
            .root
            .join("tmp")
            .join(format!(".probe-{}", Uuid::new_v4()));
        tokio::fs::write(&probe, b"ok")
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        let _ = tokio::fs::remove_file(&probe).await;
        Ok(())
    }

    fn path(&self, org: Uuid, sha: &str) -> Result<PathBuf, BlobError> {
        if !valid_sha(sha) {
            return Err(BlobError::BadKey);
        }
        Ok(self
            .root
            .join("blobs")
            .join(org.to_string())
            .join(&sha[0..2])
            .join(&sha[2..4])
            .join(sha))
    }

    /// `RelPath`: the `storage_path` column value.
    pub fn rel_path(&self, org: Uuid, sha: &str) -> Result<String, BlobError> {
        if !valid_sha(sha) {
            return Err(BlobError::BadKey);
        }
        Ok(format!("blobs/{org}/{}/{}/{sha}", &sha[0..2], &sha[2..4]))
    }

    /// `WriteStream` for an in-memory body: `(sha256 hex, size)`; refuses more than `max` bytes.
    pub async fn write(
        &self,
        org: Uuid,
        data: &[u8],
        max: i64,
    ) -> Result<(String, i64), BlobError> {
        if max <= 0 {
            return Err(BlobError::Io("max must be positive".to_owned()));
        }
        if data.len() as i64 > max {
            return Err(BlobError::TooLarge);
        }
        let sha: String = Sha256::digest(data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let destination = self.path(org, &sha)?;
        if let Ok(metadata) = tokio::fs::metadata(&destination).await
            && metadata.len() == data.len() as u64
        {
            return Ok((sha, data.len() as i64));
        }
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| BlobError::Io(e.to_string()))?;
        }
        let temp = self
            .root
            .join("tmp")
            .join(format!("up-{}.part", Uuid::new_v4()));
        tokio::fs::write(&temp, data)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        if let Err(error) = tokio::fs::rename(&temp, &destination).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(BlobError::Io(error.to_string()));
        }
        Ok((sha, data.len() as i64))
    }

    /// `Open`: the whole blob (served with range support by the handler).
    pub async fn read(&self, org: Uuid, sha: &str) -> Result<Vec<u8>, BlobError> {
        let path = self.path(org, sha)?;
        tokio::fs::read(&path)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))
    }

    /// The first `n` bytes and the total size of a blob without reading the rest (`Open` + `io.ReadFull` + `Size`).
    pub async fn head(&self, org: Uuid, sha: &str, n: usize) -> Result<(Vec<u8>, u64), BlobError> {
        use tokio::io::AsyncReadExt;
        let path = self.path(org, sha)?;
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        let size = file
            .metadata()
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?
            .len();
        let mut head = vec![0u8; n.min(size as usize)];
        file.read_exact(&mut head)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        Ok((head, size))
    }

    /// `derivedPath`: `{blob path}.{variant}` (a variant is `v<1-3 digits>.pdf|json`).
    fn derived_path(&self, org: Uuid, sha: &str, variant: &str) -> Result<PathBuf, BlobError> {
        if !valid_variant(variant) {
            return Err(BlobError::BadKey);
        }
        let mut name = self.path(org, sha)?.into_os_string();
        name.push(".");
        name.push(variant);
        Ok(PathBuf::from(name))
    }

    /// `OpenDerived`: the stored derivative, whole.
    pub async fn open_derived(
        &self,
        org: Uuid,
        sha: &str,
        variant: &str,
    ) -> Result<Vec<u8>, BlobError> {
        let path = self.derived_path(org, sha, variant)?;
        tokio::fs::read(&path)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))
    }

    /// `Ready`'s existence probe for a derivative.
    pub async fn derived_exists(&self, org: Uuid, sha: &str, variant: &str) -> bool {
        match self.derived_path(org, sha, variant) {
            Ok(path) => tokio::fs::metadata(&path).await.is_ok(),
            Err(_) => false,
        }
    }

    /// `PutDerived`: spool in `tmp/` (same filesystem) then rename; more than `max` bytes is `TooLarge`.
    pub async fn put_derived(
        &self,
        org: Uuid,
        sha: &str,
        variant: &str,
        data: &[u8],
        max: i64,
    ) -> Result<(), BlobError> {
        let destination = self.derived_path(org, sha, variant)?;
        if max <= 0 {
            return Err(BlobError::Io("max must be positive".to_owned()));
        }
        if data.len() as i64 > max {
            return Err(BlobError::TooLarge);
        }
        self.spool_and_rename("derived", &destination, data).await
    }

    /// `cachePath`: `{root}/maps/{kind}/{key[0..2]}/{key}`; `kind` is an allowlist, `key` is 16-64 lowercase hex.
    fn cache_path(&self, kind: &str, key: &str) -> Result<PathBuf, BlobError> {
        let key_ok = (16..=64).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !(kind == "maps" || kind == "geocode") || !key_ok {
            return Err(BlobError::BadKey);
        }
        Ok(self.root.join("maps").join(kind).join(&key[0..2]).join(key))
    }

    /// `CacheGet`: `None` when absent (or the key is invalid, which Go also treats as a miss).
    pub async fn cache_get(&self, kind: &str, key: &str) -> Option<Vec<u8>> {
        let path = self.cache_path(kind, key).ok()?;
        tokio::fs::read(&path).await.ok()
    }

    /// `CachePut`: capped at `max` bytes.
    pub async fn cache_put(
        &self,
        kind: &str,
        key: &str,
        data: &[u8],
        max: i64,
    ) -> Result<(), BlobError> {
        let destination = self.cache_path(kind, key)?;
        if data.len() as i64 > max {
            return Err(BlobError::TooLarge);
        }
        self.spool_and_rename("cache", &destination, data).await
    }

    async fn spool_and_rename(
        &self,
        prefix: &str,
        destination: &std::path::Path,
        data: &[u8],
    ) -> Result<(), BlobError> {
        if let Some(parent) = destination.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| BlobError::Io(e.to_string()))?;
        }
        let temp = self
            .root
            .join("tmp")
            .join(format!("{prefix}-{}.part", Uuid::new_v4()));
        tokio::fs::write(&temp, data)
            .await
            .map_err(|e| BlobError::Io(e.to_string()))?;
        if let Err(error) = tokio::fs::rename(&temp, destination).await {
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(BlobError::Io(error.to_string()));
        }
        Ok(())
    }

    pub async fn exists(&self, org: Uuid, sha: &str) -> bool {
        match self.path(org, sha) {
            Ok(path) => tokio::fs::metadata(&path).await.is_ok(),
            Err(_) => false,
        }
    }
}

// ---------------------------------------------------------------------------------------------------------
// multipart
// ---------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub content_type: String,
    pub data: Vec<u8>,
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > haystack.len() || needle.is_empty() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|index| index + from)
}

/// Minimal `multipart/form-data` reader. `None` when the content type has no boundary or the body is malformed.
pub fn parse_multipart(content_type: &str, body: &[u8]) -> Option<Vec<Part>> {
    let boundary = content_type
        .split(';')
        .filter_map(|piece| piece.trim().strip_prefix("boundary="))
        .next()?
        .trim_matches('"');
    if boundary.is_empty() {
        return None;
    }
    let first = format!("--{boundary}").into_bytes();
    let separator = format!("\r\n--{boundary}").into_bytes();
    let mut parts = Vec::new();
    let mut position = find(body, &first, 0)? + first.len();
    loop {
        if body.get(position..position + 2) == Some(b"--") {
            break;
        }
        // skip the CRLF after the boundary line
        if body.get(position..position + 2) == Some(b"\r\n") {
            position += 2;
        }
        let header_end = find(body, b"\r\n\r\n", position)?;
        let headers = String::from_utf8_lossy(&body[position..header_end]).into_owned();
        let data_start = header_end + 4;
        let data_end = find(body, &separator, data_start)?;
        let disposition = headers
            .lines()
            .find(|line| line.to_lowercase().starts_with("content-disposition"))?
            .to_owned();
        let attribute = |name: &str| {
            let key = format!("{name}=\"");
            disposition
                .find(&key)
                .and_then(|index| disposition[index + key.len()..].split('"').next())
                .map(str::to_owned)
        };
        let part_type = headers
            .lines()
            .find(|line| line.to_lowercase().starts_with("content-type:"))
            .map(|line| line[13..].trim().to_owned())
            .unwrap_or_default();
        parts.push(Part {
            name: attribute("name").unwrap_or_default(),
            filename: attribute("filename"),
            content_type: part_type,
            data: body[data_start..data_end].to_vec(),
        });
        position = data_end + separator.len();
    }
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grant_round_trips_and_rejects_tampering_and_expiry() {
        let signer = Signer::new("0123456789abcdef0123456789abcdef").unwrap();
        let grant = Grant {
            attachment_id: "a".into(),
            org_id: "o".into(),
            user_id: "u".into(),
            exp_unix: 2_000_000_000,
            kind: String::new(),
        };
        let token = signer.sign(&grant);
        assert_eq!(signer.verify(&token, 1_900_000_000), Some(grant.clone()));
        assert_eq!(signer.verify(&token, 2_000_000_001), None, "expired");
        let mut tampered = token.clone();
        tampered.insert(3, 'x');
        assert_eq!(signer.verify(&tampered, 1), None);
        assert_eq!(signer.verify("nodot", 1), None);
        let other = Signer::new("fedcba9876543210fedcba9876543210").unwrap();
        assert_eq!(other.verify(&token, 1), None, "different secret");
        assert!(Signer::new("short").is_err());
    }

    #[test]
    fn wire_payload_omits_an_empty_kind() {
        let signer = Signer::new("0123456789abcdef0123456789abcdef").unwrap();
        let token = signer.sign(&Grant {
            attachment_id: "a".into(),
            org_id: "o".into(),
            user_id: "u".into(),
            exp_unix: 5,
            kind: String::new(),
        });
        let payload =
            String::from_utf8(base64url_decode(token.split('.').next().unwrap()).unwrap()).unwrap();
        assert_eq!(payload, r#"{"a":"a","o":"o","u":"u","e":5}"#);
        let recording = signer.sign(&Grant {
            attachment_id: "a".into(),
            org_id: "o".into(),
            user_id: "u".into(),
            exp_unix: 5,
            kind: "r".into(),
        });
        let payload =
            String::from_utf8(base64url_decode(recording.split('.').next().unwrap()).unwrap())
                .unwrap();
        assert!(payload.ends_with(r#","k":"r"}"#));
    }

    #[test]
    fn sniffing_prefers_content_over_claims() {
        assert_eq!(
            sniff(b"\x89PNG\r\n\x1a\nxxxx", "text/html", "a.html"),
            "image/png"
        );
        assert_eq!(sniff(b"hello world", "", "notes.txt"), "text/plain");
        assert_eq!(
            sniff(b"\x00\x01\x02\x03", "image/png", "x.bin"),
            "image/png",
            "declared type on the inline list is accepted for opaque bytes"
        );
        assert_eq!(
            sniff(b"\x00\x01\x02\x03", "application/x-evil", "x.bin"),
            "application/octet-stream"
        );
        assert_eq!(sniff(b"\x00\x00\x00\x18ftypmp42abcd", "", ""), "video/mp4");
        assert_eq!(sniff(b"RIFF\x00\x00\x00\x00WEBPVP8 ", "", ""), "image/webp");
        assert_eq!(sniff(b"\x00\x01\x02\x03", "", "clip.MP3"), "audio/mpeg");
    }

    #[test]
    fn only_allow_listed_types_are_inline() {
        assert_eq!(serve_as("image/png"), ("image/png".to_owned(), true));
        assert_eq!(
            serve_as("text/html"),
            ("application/octet-stream".to_owned(), false)
        );
        assert_eq!(serve_as("audio/x-wav"), ("audio/wav".to_owned(), true));
        let (_, disposition) = serve_headers("image/png", "a.png", true);
        assert!(disposition.starts_with("attachment;"));
    }

    #[test]
    fn filenames_are_sanitised() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("  "), "file");
        assert_eq!(sanitize_filename("..."), "file");
        assert_eq!(sanitize_filename("a\u{7}b.txt"), "ab.txt");
        assert_eq!(sanitize_filename(&"x".repeat(300)).len(), 255);
        assert_eq!(
            content_disposition(true, "é\"x.png"),
            "inline; filename=\"__x.png\"; filename*=UTF-8''%C3%A9%22x.png"
        );
    }

    #[test]
    fn multipart_reads_the_file_part() {
        let body = b"--XX\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nDATA\r\n--XX--\r\n";
        let parts = parse_multipart("multipart/form-data; boundary=XX", body).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(
            (
                parts[1].name.as_str(),
                parts[1].filename.as_deref(),
                parts[1].content_type.as_str()
            ),
            ("file", Some("a.txt"), "text/plain")
        );
        assert_eq!(parts[1].data, b"DATA");
        assert!(parse_multipart("text/plain", body).is_none());
    }

    #[tokio::test]
    async fn blob_keys_are_validated_before_they_become_paths() {
        let store = BlobStore::new("/nonexistent-root");
        assert!(matches!(
            store.rel_path(Uuid::nil(), "../../x"),
            Err(BlobError::BadKey)
        ));
        assert!(store.rel_path(Uuid::nil(), &"a".repeat(64)).is_ok());
        assert!(!store.exists(Uuid::nil(), "nothex").await);
    }
}
