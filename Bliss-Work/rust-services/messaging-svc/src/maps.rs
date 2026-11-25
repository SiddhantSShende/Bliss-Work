//! Server-side map proxy: ports of `internal/api/maps.go` (`GET /api/v1/maps/static`), `geocode.go` +
//! `geocode_fetch.go` (`GET /api/v1/maps/reverse`, `GET /api/v1/maps/whereami`).
//!
//! The browser never talks to the map provider: the server fetches (so the user's IP never reaches the provider and the
//! API key stays off the client), caches on disk under `{MEDIA_ROOT}/maps/{maps|geocode}/..` and answers `204` whenever the
//! feature is off (`MAPS_STATIC_API_KEY` unset) or the provider fails. The API key is a billing credential: it is part of
//! the provider URL, so provider errors are logged WITHOUT their URL (`reqwest::Error::without_url`), as Go's
//! `stripRequestURL` does.
//!
//! DIFFERENCES: `singleflight` is a `tokio::sync::watch` fan-out whose leader runs in its own task with the 5 s provider
//! timeout (Go runs the leader in the first caller's request context); cache hits are served through the in-memory
//! `serve_bytes` (ETag-less, `Range` supported, no `Last-Modified`); a coordinate is parsed with Rust `f64::from_str` (Go's
//! `ParseFloat` also accepts hex floats, which this rejects).
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use axum::http::Request;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::apierror::ApiError;
use crate::app::AppState;
use crate::config::MapsConfig;
use crate::gojson::{empty_response, json_response};
use crate::http::{query_get, split};
use crate::media_api::serve_bytes;
use crate::{reqctx, slog};

pub const STATIC_MAP_WIDTH: u32 = 480;
pub const STATIC_MAP_HEIGHT: u32 = 240;
/// 2 MB: a 480x240 PNG is ~40 KB.
pub const STATIC_MAP_MAX_SIZE: usize = 2 << 20;
const STATIC_MAP_TIMEOUT: Duration = Duration::from_secs(5);
const STATIC_MAP_TTL: &str = "public, max-age=86400";
const GEOCODE_TIMEOUT: Duration = Duration::from_secs(5);
/// A formatted address is a few hundred bytes.
const GEOCODE_MAX_SIZE: usize = 64 << 10;
const IP_ACCURACY_METERS: i64 = 25_000;

/// `singleflight.Group` for a `Clone` result: concurrent callers with one key share ONE execution. The leader runs in its
/// own task, so it finishes (and fills the cache) even if the first caller goes away.
pub struct Singleflight<T: Clone + Send + Sync + 'static> {
    #[allow(
        clippy::type_complexity,
        reason = "one-off nested type; a named alias would not clarify it"
    )]
    calls: Mutex<HashMap<String, watch::Receiver<Option<Result<T, String>>>>>,
}

impl<T: Clone + Send + Sync + 'static> Default for Singleflight<T> {
    fn default() -> Self {
        Self {
            calls: Mutex::new(HashMap::new()),
        }
    }
}

impl<T: Clone + Send + Sync + 'static> Singleflight<T> {
    pub async fn run<F>(self: &Arc<Self>, key: String, work: F) -> Result<T, String>
    where
        F: Future<Output = Result<T, String>> + Send + 'static,
    {
        let mut receiver = {
            let mut calls = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
            match calls.get(&key) {
                Some(existing) => existing.clone(),
                None => {
                    let (sender, receiver) = watch::channel(None);
                    calls.insert(key.clone(), receiver.clone());
                    let group = Arc::clone(self);
                    tokio::spawn(async move {
                        let result = work.await;
                        let _ = sender.send(Some(result));
                        group
                            .calls
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&key);
                    });
                    receiver
                }
            }
        };
        match receiver.wait_for(|value| value.is_some()).await {
            Ok(value) => (*value)
                .clone()
                .unwrap_or_else(|| Err("singleflight: no result".to_owned())),
            Err(_) => Err("singleflight: leader dropped".to_owned()),
        }
    }
}

/// `ipinfo` answer of `GET /maps/whereami`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct WhereAmI {
    pub lat: f64,
    pub lng: f64,
    pub accuracy: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// Everything the three routes share.
#[derive(Clone)]
pub struct MapsState {
    pub cfg: MapsConfig,
    pub http: reqwest::Client,
    map_flight: Arc<Singleflight<()>>,
    label_flight: Arc<Singleflight<String>>,
    ip_flight: Arc<Singleflight<WhereAmI>>,
}

impl MapsState {
    pub fn new(cfg: MapsConfig) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .build()
            .map_err(|error| format!("maps client: {error}"))?;
        Ok(Self {
            cfg,
            http,
            map_flight: Arc::new(Singleflight::default()),
            label_flight: Arc::new(Singleflight::default()),
            ip_flight: Arc::new(Singleflight::default()),
        })
    }

    fn provider_is_geoapify(&self) -> bool {
        self.cfg.provider == "geoapify" || self.cfg.provider.is_empty()
    }
}

/// `parseCoord`: a finite number within `[-limit, limit]`.
pub fn parse_coord(raw: &str, limit: f64) -> Option<f64> {
    if raw.is_empty() {
        return None;
    }
    let value: f64 = raw.parse().ok()?;
    if value.is_nan() || value < -limit || value > limit {
        return None;
    }
    Some(value)
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `url.QueryEscape`.
pub fn query_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Read at most `limit` bytes (`io.LimitReader`), reporting whether more was available.
async fn read_limited(
    response: &mut reqwest::Response,
    limit: usize,
) -> Result<(Vec<u8>, bool), String> {
    let mut out: Vec<u8> = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if out.len() + chunk.len() > limit {
                    let room = limit.saturating_sub(out.len());
                    out.extend_from_slice(&chunk[..room]);
                    return Ok((out, true));
                }
                out.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok((out, false)),
            Err(error) => return Err(error.without_url().to_string()),
        }
    }
}

/// `getJSON`: GET with the 5 s timeout, 200 only, at most 64 KiB.
async fn get_json(http: &reqwest::Client, endpoint: &str) -> Result<Vec<u8>, String> {
    let mut response = http
        .get(endpoint)
        .timeout(GEOCODE_TIMEOUT)
        .send()
        .await
        .map_err(|error| format!("geocode provider request failed: {}", error.without_url()))?;
    if response.status().as_u16() != 200 {
        return Err(format!(
            "geocode provider returned {}",
            response.status().as_u16()
        ));
    }
    Ok(read_limited(&mut response, GEOCODE_MAX_SIZE).await?.0)
}

fn static_map_url(cfg: &MapsConfig, lat: &str, lng: &str, zoom: u32) -> Result<String, String> {
    match cfg.provider.as_str() {
        "geoapify" | "" => Ok(format!(
            "https://maps.geoapify.com/v1/staticmap?style=osm-bright&width={STATIC_MAP_WIDTH}&height={STATIC_MAP_HEIGHT}\
             &zoom={zoom}&center=lonlat:{lng},{lat}&marker=lonlat:{lng},{lat};type:material;color:%23aa3939;size:small&apiKey={}",
            cfg.api_key
        )),
        "maptiler" => Ok(format!(
            "https://api.maptiler.com/maps/streets-v2/static/{lng},{lat},{zoom}/{STATIC_MAP_WIDTH}x{STATIC_MAP_HEIGHT}.png?key={}",
            cfg.api_key
        )),
        other => Err(format!("unknown map provider {other:?}")),
    }
}

/// `fetchStaticMap`: provider -> disk cache.
async fn fetch_static_map(
    state: MapsState,
    blobs: crate::media::BlobStore,
    key: String,
    lat: String,
    lng: String,
    zoom: u32,
) -> Result<(), String> {
    let url = static_map_url(&state.cfg, &lat, &lng, zoom)?;
    let mut response = state
        .http
        .get(url)
        .timeout(STATIC_MAP_TIMEOUT)
        .send()
        .await
        .map_err(|error| format!("map provider request failed: {}", error.without_url()))?;
    if response.status().as_u16() != 200 {
        return Err(format!(
            "map provider returned {}",
            response.status().as_u16()
        ));
    }
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if !content_type.starts_with("image/") {
        return Err(format!(
            "map provider returned content-type {content_type:?}"
        ));
    }
    let (body, exceeded) = read_limited(&mut response, STATIC_MAP_MAX_SIZE + 1).await?;
    if exceeded || body.len() > STATIC_MAP_MAX_SIZE {
        return Err("blob: file exceeds the maximum size".to_owned());
    }
    blobs
        .cache_put("maps", &key, &body, STATIC_MAP_MAX_SIZE as i64)
        .await
        .map_err(|error| error.to_string())
}

fn png_response(headers: &axum::http::HeaderMap, data: Vec<u8>) -> Response {
    serve_bytes(
        headers,
        data,
        vec![
            ("content-type", "image/png".to_owned()),
            ("cache-control", STATIC_MAP_TTL.to_owned()),
        ],
    )
}

fn coords(query: &[(String, String)]) -> Result<(f64, f64), ApiError> {
    let lat = parse_coord(query_get(query, "lat"), 90.0)
        .ok_or_else(|| ApiError::bad_request("lat must be between -90 and 90"))?;
    let lng = parse_coord(query_get(query, "lng"), 180.0)
        .ok_or_else(|| ApiError::bad_request("lng must be between -180 and 180"))?;
    Ok((lat, lng))
}

/// `GET /api/v1/maps/static?lat=&lng=&z=` (`staticMap`): a cached 480x240 PNG, or `204`.
pub async fn static_map(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (headers, query, _) = split(request).await;
    if state.maps.cfg.api_key.is_empty() {
        return empty_response(204);
    }
    let (lat, lng) = match coords(&query) {
        Ok(found) => found,
        Err(error) => return error.into_response(),
    };
    let mut zoom: u32 = 15;
    let raw_zoom = query_get(&query, "z");
    if !raw_zoom.is_empty() {
        match raw_zoom.parse::<i64>() {
            Ok(z) if (1..=19).contains(&z) => zoom = z as u32,
            _ => return ApiError::bad_request("z must be between 1 and 19").into_response(),
        }
    }
    let lat_text = format!("{lat:.5}");
    let lng_text = format!("{lng:.5}");
    let key = sha256_hex(&format!(
        "{}|{zoom}|{STATIC_MAP_WIDTH}x{STATIC_MAP_HEIGHT}|{lat_text}|{lng_text}",
        state.maps.cfg.provider
    ));

    if let Some(data) = state.blobs.cache_get("maps", &key).await {
        return png_response(&headers, data);
    }
    let fetched = state
        .maps
        .map_flight
        .run(
            key.clone(),
            fetch_static_map(
                state.maps.clone(),
                state.blobs.clone(),
                key.clone(),
                lat_text,
                lng_text,
                zoom,
            ),
        )
        .await;
    if let Err(error) = fetched {
        slog::warn(
            "static map unavailable",
            &[
                ("err", json!(error)),
                ("request_id", json!(reqctx::current())),
            ],
        );
        return empty_response(204);
    }
    match state.blobs.cache_get("maps", &key).await {
        Some(data) => png_response(&headers, data),
        None => empty_response(204),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GeoapifyReverse {
    results: Option<Vec<GeoapifyResult>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct GeoapifyResult {
    formatted: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct MaptilerReverse {
    features: Option<Vec<MaptilerFeature>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct MaptilerFeature {
    place_name: Option<String>,
}

/// `fetchReverse`: the formatted address for a coordinate (`""` when the provider has none; only a non-empty label is
/// cached).
async fn fetch_reverse(
    state: MapsState,
    blobs: crate::media::BlobStore,
    key: String,
    lat: String,
    lng: String,
) -> Result<String, String> {
    let endpoint = match state.cfg.provider.as_str() {
        "geoapify" | "" => format!(
            "https://api.geoapify.com/v1/geocode/reverse?lat={lat}&lon={lng}&format=json&limit=1&apiKey={}",
            query_escape(&state.cfg.api_key)
        ),
        "maptiler" => format!(
            "https://api.maptiler.com/geocoding/{lng},{lat}.json?limit=1&key={}",
            query_escape(&state.cfg.api_key)
        ),
        other => return Err(format!("unknown map provider {other:?}")),
    };
    let body = get_json(&state.http, &endpoint).await?;
    let label = if state.provider_is_geoapify() {
        let parsed: GeoapifyReverse =
            serde_json::from_slice(&body).map_err(|error| error.to_string())?;
        parsed
            .results
            .unwrap_or_default()
            .into_iter()
            .next()
            .and_then(|result| result.formatted)
            .unwrap_or_default()
    } else {
        let parsed: MaptilerReverse =
            serde_json::from_slice(&body).map_err(|error| error.to_string())?;
        parsed
            .features
            .unwrap_or_default()
            .into_iter()
            .next()
            .and_then(|feature| feature.place_name)
            .unwrap_or_default()
    };
    if label.is_empty() {
        return Ok(String::new());
    }
    let _ = blobs
        .cache_put("geocode", &key, label.as_bytes(), GEOCODE_MAX_SIZE as i64)
        .await;
    Ok(label)
}

fn write_label(label: &str) -> Response {
    let mut response = json_response(200, &json!({ "label": label }));
    response.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("public, max-age=86400"),
    );
    response
}

/// `GET /api/v1/maps/reverse?lat=&lng=` (`reverseGeocode`): `{"label": "..."}` or `204`.
pub async fn reverse_geocode(State(state): State<AppState>, request: Request<Body>) -> Response {
    let (_, query, _) = split(request).await;
    if state.maps.cfg.api_key.is_empty() {
        return empty_response(204);
    }
    let (lat, lng) = match coords(&query) {
        Ok(found) => found,
        Err(error) => return error.into_response(),
    };
    // Four decimals (~11 m) is the cache resolution for a place name.
    let lat_text = format!("{lat:.4}");
    let lng_text = format!("{lng:.4}");
    let key = sha256_hex(&format!(
        "rev|{}|{lat_text}|{lng_text}",
        state.maps.cfg.provider
    ));

    if let Some(bytes) = state.blobs.cache_get("geocode", &key).await {
        let bytes = &bytes[..bytes.len().min(GEOCODE_MAX_SIZE)];
        if !bytes.is_empty() {
            return write_label(&String::from_utf8_lossy(bytes));
        }
    }
    let label = state
        .maps
        .label_flight
        .run(
            key.clone(),
            fetch_reverse(
                state.maps.clone(),
                state.blobs.clone(),
                key,
                lat_text,
                lng_text,
            ),
        )
        .await;
    match label {
        Err(error) => {
            slog::warn(
                "reverse geocode unavailable",
                &[
                    ("err", json!(error)),
                    ("request_id", json!(reqctx::current())),
                ],
            );
            empty_response(204)
        }
        Ok(label) if label.is_empty() => empty_response(204),
        Ok(label) => write_label(&label),
    }
}

/// `net.IP.IsGlobalUnicast() && !IsPrivate()`.
pub fn is_public_unicast(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => public_v4(v4),
            None => public_v6(v6),
        },
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    !(ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_private())
}

fn public_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    let link_local = (first & 0xffc0) == 0xfe80;
    let unique_local = (first & 0xfe00) == 0xfc00;
    !(ip.is_unspecified() || ip.is_loopback() || ip.is_multicast() || link_local || unique_local)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IpInfo {
    location: IpLocation,
    city: IpName,
    country: IpName,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct IpLocation {
    latitude: Option<f64>,
    longitude: Option<f64>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct IpName {
    name: Option<String>,
}

/// `fetchIPLocation`: a coarse (city-level) position for a public IP via Geoapify `ipinfo`.
async fn fetch_ip_location(state: MapsState, ip: String) -> Result<WhereAmI, String> {
    let endpoint = format!(
        "https://api.geoapify.com/v1/ipinfo?ip={}&apiKey={}",
        query_escape(&ip),
        query_escape(&state.cfg.api_key)
    );
    let body = get_json(&state.http, &endpoint).await?;
    let parsed: IpInfo = serde_json::from_slice(&body).map_err(|error| error.to_string())?;
    let (lat, lng) = (
        parsed.location.latitude.unwrap_or(0.0),
        parsed.location.longitude.unwrap_or(0.0),
    );
    if lat == 0.0 && lng == 0.0 {
        return Err("provider returned no location".to_owned());
    }
    let city = parsed.city.name.unwrap_or_default();
    let country = parsed.country.name.unwrap_or_default();
    let label = if !city.is_empty() && !country.is_empty() {
        format!("{city}, {country}")
    } else if city.is_empty() {
        country
    } else {
        city
    };
    Ok(WhereAmI {
        lat,
        lng,
        accuracy: IP_ACCURACY_METERS,
        label,
    })
}

/// `GET /api/v1/maps/whereami` (`whereami`): a coarse position by the caller's public IP, or `204`.
pub async fn whereami(State(state): State<AppState>, request: Request<Body>) -> Response {
    if state.maps.cfg.api_key.is_empty() || !state.maps.provider_is_geoapify() {
        return empty_response(204);
    }
    let peer = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0);
    let (headers, _, _) = split(request).await;
    let ip = state.limiter.client_ip(&headers, peer);
    match ip.parse::<IpAddr>() {
        Ok(parsed) if is_public_unicast(parsed) => {}
        _ => return empty_response(204),
    }
    let key = sha256_hex(&format!("ip|{ip}"));
    match state
        .maps
        .ip_flight
        .run(key, fetch_ip_location(state.maps.clone(), ip))
        .await
    {
        Err(error) => {
            slog::warn(
                "ip location unavailable",
                &[
                    ("err", json!(error)),
                    ("request_id", json!(reqctx::current())),
                ],
            );
            empty_response(204)
        }
        Ok(found) => {
            let mut response = json_response(200, &found);
            response.headers_mut().insert(
                "cache-control",
                axum::http::HeaderValue::from_static("private, no-store"),
            );
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_are_bounded() {
        assert_eq!(parse_coord("48.8566", 90.0), Some(48.8566));
        assert_eq!(parse_coord("-90", 90.0), Some(-90.0));
        assert_eq!(parse_coord("90.0001", 90.0), None);
        assert_eq!(parse_coord("", 90.0), None);
        assert_eq!(parse_coord("nan", 90.0), None);
        assert_eq!(parse_coord("inf", 180.0), None);
        assert_eq!(parse_coord("abc", 180.0), None);
    }

    #[test]
    fn query_escape_matches_go() {
        assert_eq!(query_escape("a b&c=d/é"), "a+b%26c%3Dd%2F%C3%A9");
        assert_eq!(query_escape("AZaz09-_.~"), "AZaz09-_.~");
    }

    #[test]
    fn static_map_urls_follow_the_provider() {
        let geoapify = MapsConfig {
            provider: "geoapify".to_owned(),
            api_key: "K".to_owned(),
        };
        let url = static_map_url(&geoapify, "48.85660", "2.35220", 15).unwrap();
        assert!(url.starts_with("https://maps.geoapify.com/v1/staticmap?style=osm-bright&width=480&height=240&zoom=15&center=lonlat:2.35220,48.85660"));
        assert!(url.contains("color:%23aa3939;size:small&apiKey=K"));
        let maptiler = MapsConfig {
            provider: "maptiler".to_owned(),
            api_key: "K".to_owned(),
        };
        assert_eq!(
            static_map_url(&maptiler, "1.00000", "2.00000", 3).unwrap(),
            "https://api.maptiler.com/maps/streets-v2/static/2.00000,1.00000,3/480x240.png?key=K"
        );
        let other = MapsConfig {
            provider: "x".to_owned(),
            api_key: "K".to_owned(),
        };
        assert!(static_map_url(&other, "0", "0", 1).is_err());
        assert!(
            static_map_url(
                &MapsConfig {
                    provider: String::new(),
                    api_key: "K".into()
                },
                "0",
                "0",
                1
            )
            .is_ok()
        );
    }

    #[test]
    fn cache_keys_are_hex_sha256() {
        let key = sha256_hex("rev|geoapify|48.8566|2.3522");
        assert_eq!(key.len(), 64);
        assert!(
            key.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }

    #[test]
    fn only_public_unicast_addresses_are_geolocated() {
        for public in ["8.8.8.8", "2001:4860:4860::8888", "::ffff:8.8.8.8"] {
            assert!(is_public_unicast(public.parse().unwrap()), "{public}");
        }
        for private in [
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "127.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "::1",
            "fe80::1",
            "fc00::1",
            "::",
            "ff02::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(!is_public_unicast(private.parse().unwrap()), "{private}");
        }
    }

    #[test]
    fn whereami_omits_an_empty_label() {
        let with = serde_json::to_string(&WhereAmI {
            lat: 1.5,
            lng: 2.5,
            accuracy: 25000,
            label: "Paris, France".into(),
        })
        .unwrap();
        assert_eq!(
            with,
            r#"{"lat":1.5,"lng":2.5,"accuracy":25000,"label":"Paris, France"}"#
        );
        let without = serde_json::to_string(&WhereAmI {
            lat: 1.5,
            lng: 2.5,
            accuracy: 25000,
            label: String::new(),
        })
        .unwrap();
        assert_eq!(without, r#"{"lat":1.5,"lng":2.5,"accuracy":25000}"#);
    }
}
