//! `/healthz`, `/metrics`, `/readyz` (`app/main.py`).
//!
//! * `/healthz` -> `{"status":"ok"}` (no version key, unlike sticky-svc).
//! * `/metrics` -> unauthenticated Prometheus exposition (not in OpenAPI).
//! * `/readyz` -> database `SELECT 1` (a database failure is an UNHANDLED error in legacy: 500 envelope, not
//!   503), then fails closed with `503 {"status":"not_ready","reason":...,"missing":[names]}` when Razorpay is
//!   enabled but a required setting is missing. Never echoes values.
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::error::Res;
use crate::log_event;
use crate::state::AppState;
use crate::store;

pub async fn healthz() -> Json<serde_json::Value> {
    Json(json!({"status": "ok"}))
}

pub async fn metrics(State(state): State<AppState>) -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.render(),
    )
        .into_response()
}

pub async fn readyz(State(state): State<AppState>) -> Res<Response> {
    store::ping(&state.store).await?;
    let missing = state.settings.razorpay_config_errors();
    if !missing.is_empty() {
        log_event!(
            error,
            "billing_not_ready_razorpay_config",
            missing = missing
        );
        let body = json!({
            "status": "not_ready",
            "reason": "Razorpay is enabled but required configuration is missing",
            "missing": missing,
        });
        return Ok((StatusCode::SERVICE_UNAVAILABLE, Json(body)).into_response());
    }
    Ok(Json(json!({"status": "ready"})).into_response())
}
