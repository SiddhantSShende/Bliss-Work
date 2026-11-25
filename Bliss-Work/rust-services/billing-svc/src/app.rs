//! The router: every legacy route, method and path (`app/routes/__init__.py`, `app/main.py`), the legacy
//! 404/405 JSON bodies, and the layer stack.
//!
//! Public (JWT, prefix `/api/v1/billing`): `GET balance`, `GET ledger`, `GET balance/reconcile`,
//! `GET|POST packages`, `GET|PATCH packages/{id}`, `GET pricing`, `PUT pricing/{key}`, `POST purchases/quote`,
//! `POST purchases`, `GET purchases/{id}`, `POST purchases/{id}/retry`, `POST purchases/{id}/confirm`,
//! `GET donations/limits`, `GET|POST donations`, `GET donations/{id}` (no `confirm`: AEIV settles donations).
//! Webhook (HMAC): `POST /webhooks/razorpay`.
//! Internal (`X-Internal-Token`): `PUT /internal/v1/billing/orgs/{org_id}/init`,
//! `POST|DELETE /internal/v1/billing/orgs/{org_id}/memberships/{user_id}`.
//! Internal donations (`X-Internal-Token`, auth-svc): `GET /internal/v1/billing/donations/pending`,
//! `GET /internal/v1/billing/donations/{id}`, `POST /internal/v1/billing/donations/apply`.
//! Operational: `GET /healthz`, `GET /readyz`, `GET /metrics`.
//!
//! Layer order, innermost to outermost (legacy: request id inside body size inside CORS), and HTTP RED metrics
//! outermost so 413/400 answered by the body-size layer are counted. `/docs`, `/redoc`, `/openapi.json` (served by
//! FastAPI outside production) are not reproduced.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post, put};

use crate::middleware::{Cors, body_size_middleware, cors_middleware, request_id_middleware};
use crate::routes::{
    self, balance, catalog, donations, donations_internal, health, internal, method_not_allowed,
    purchases, resolution, webhook,
};
use crate::state::AppState;

const P: &str = "/api/v1/billing";

pub fn router(state: AppState) -> Router {
    let web_origin: Arc<str> = Arc::from(state.settings.web_origin.as_str());
    let m_get = method_not_allowed("GET, HEAD");
    let m_post = method_not_allowed("POST");
    let m_put = method_not_allowed("PUT");

    let app = Router::new()
        .route("/healthz", get(health::healthz).fallback(m_get.clone()))
        .route("/metrics", get(health::metrics).fallback(m_get.clone()))
        .route("/readyz", get(health::readyz).fallback(m_get.clone()))
        .route(
            &format!("{P}/balance"),
            get(balance::get_balance).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/ledger"),
            get(balance::list_ledger).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/balance/reconcile"),
            get(balance::reconcile).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/packages"),
            get(catalog::list_packages)
                .post(catalog::create_package)
                .fallback(method_not_allowed("GET, HEAD, POST")),
        )
        .route(
            &format!("{P}/packages/{{package_id}}"),
            get(catalog::get_package)
                .patch(catalog::update_package)
                .fallback(method_not_allowed("GET, HEAD, PATCH")),
        )
        .route(
            &format!("{P}/pricing"),
            get(catalog::list_pricing).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/pricing/{{key}}"),
            put(catalog::update_pricing).fallback(m_put.clone()),
        )
        .route(
            &format!("{P}/purchases/quote"),
            post(purchases::quote_purchase).fallback(m_post.clone()),
        )
        .route(
            &format!("{P}/purchases"),
            post(purchases::initiate_purchase).fallback(m_post.clone()),
        )
        .route(
            &format!("{P}/purchases/{{purchase_id}}"),
            get(purchases::get_purchase).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/purchases/{{purchase_id}}/retry"),
            post(resolution::retry_purchase).fallback(m_post.clone()),
        )
        .route(
            &format!("{P}/purchases/{{purchase_id}}/confirm"),
            post(resolution::confirm_purchase).fallback(m_post.clone()),
        )
        .route(
            &format!("{P}/donations/limits"),
            get(donations::donation_limits).fallback(m_get.clone()),
        )
        .route(
            &format!("{P}/donations"),
            get(donations::list_donations)
                .post(donations::initiate_donation)
                .fallback(method_not_allowed("GET, HEAD, POST")),
        )
        .route(
            &format!("{P}/donations/{{donation_id}}"),
            get(donations::get_donation).fallback(m_get.clone()),
        )
        .route(
            "/webhooks/razorpay",
            post(webhook::razorpay_webhook).fallback(m_post),
        )
        .route(
            "/internal/v1/billing/donations/pending",
            get(donations_internal::list_pending).fallback(m_get.clone()),
        )
        .route(
            "/internal/v1/billing/donations/apply",
            // Declared after `/{donation_id}` in legacy: GET `/apply` is that route with id "apply" (401 / 404),
            // and any other method is the 405 of `/{donation_id}` (`Allow: GET, HEAD`).
            post(donations_internal::apply)
                .get(donations_internal::get_donation_named_apply)
                .fallback(m_get.clone()),
        )
        .route(
            "/internal/v1/billing/donations/{donation_id}",
            get(donations_internal::get_donation).fallback(m_get.clone()),
        )
        .route(
            "/internal/v1/billing/orgs/{org_id}/init",
            put(internal::init_org_billing).fallback(m_put),
        )
        .route(
            "/internal/v1/billing/orgs/{org_id}/memberships/{user_id}",
            post(internal::set_membership_commitment)
                .delete(internal::release_membership_commitment)
                .fallback(method_not_allowed("DELETE, POST")),
        )
        .fallback(routes::not_found)
        .with_state(state);

    // Innermost to outermost: request id, body size, CORS (legacy `add_middleware` order), then metrics.
    let app = app
        .layer(axum::middleware::from_fn(request_id_middleware))
        .layer(axum::middleware::from_fn(body_size_middleware))
        .layer(axum::middleware::from_fn_with_state(
            Cors { web_origin },
            cors_middleware,
        ));
    // Outermost layer: HTTP RED metrics must see every response, including the 400/413 of the body-size layer.
    bliss_http_metrics::instrument(app)
}
