//! `routes/jwks.py`: the public JWKS document and the health probes (no auth), plus `/metrics`.
//!
//! * `GET /.well-known/jwks.json`: [`crate::keys::SigningKeys::jwks`] (current key + the previous one during rotation).
//! * `GET /healthz`: `{"status":"ok","version":<IMAGE_TAG|dev>}`; does NOT touch the database.
//! * `GET /readyz`: a bounded (3 s) `SELECT 1`; 503 `{"status":"not ready"}` (NOT the error envelope) on any failure.
//! * `GET /metrics`: the Prometheus exposition (unauthenticated, scraped directly).
//!
//! STATUS: written without a compiler; never compiled or executed.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::{Value, json};

use crate::dbx;
use crate::state::AppState;

pub async fn jwks(State(state): State<AppState>) -> Json<Value> {
    Json(state.keys.jwks())
}

pub async fn healthz(State(state): State<AppState>) -> Json<Value> {
    Json(json!({"status": "ok", "version": state.settings.image_tag}))
}

pub async fn readyz(State(state): State<AppState>) -> impl IntoResponse {
    let check = async {
        let mut tx = dbx::begin_worker(&state.db)
            .await
            .map_err(|e| e.to_string())?;
        sqlx::query("SELECT 1")
            .execute(tx.conn())
            .await
            .map_err(|e| e.to_string())?;
        tx.commit().await.map_err(|e| e.to_string())
    };
    match tokio::time::timeout(std::time::Duration::from_secs(3), check).await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({"status": "ready"}))),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "readyz_db_unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "not ready"})),
            )
        }
        Err(_) => {
            tracing::warn!(error = "timeout", "readyz_db_unreachable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "not ready"})),
            )
        }
    }
}

pub async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    state.metrics.render()
}
