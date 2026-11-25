//! Shared application state.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::sync::Arc;

use bliss_auth::authenticate::Authenticator;
use bliss_auth::jwks::HttpJwksFetcher;
use bliss_redis::Redis;
use metrics_exporter_prometheus::PrometheusHandle;

use crate::config::Settings;
use crate::exemptions::Exemptions;
use crate::fx::Fx;
use crate::razorpay::Razorpay;
use crate::store::Store;

pub type AuthFlow = Authenticator<HttpJwksFetcher, Redis>;

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub settings: Arc<Settings>,
    pub auth: Arc<AuthFlow>,
    pub razorpay: Arc<Razorpay>,
    pub fx: Arc<Fx>,
    pub exemptions: Arc<Exemptions>,
    pub metrics: PrometheusHandle,
}

/// The services the background jobs need (no HTTP, no auth).
#[derive(Clone)]
pub struct JobDeps {
    pub store: Store,
    pub settings: Arc<Settings>,
    pub razorpay: Arc<Razorpay>,
    pub exemptions: Arc<Exemptions>,
}
