//! billing-svc, ported from `services/billing-svc` (Python/FastAPI).
//!
//! Layout (legacy file -> module): `config.py` -> `config`; `main.py` -> `app` + `main`; `auth.py`,
//! `platform_authz.py` -> `auth`; `errors.py` -> `error` (+ `bliss-error`); `middleware.py` -> `middleware`;
//! `schemas.py` -> `dto` + `validate`; `razorpay.py` -> `razorpay`; `fx.py` -> `fx`; `pricing_quote.py` ->
//! `pricing`; `ledger.py` -> `ledger`; `purchase_settlement.py` -> `settlement`;
//! `purchase_order_orchestration.py` + `purchase_attempts.py` -> `orders`; `renewal.py` -> `renewal`;
//! `membership_commitment.py` -> `commitment`; `reconciliation.py` -> `reconciliation`; `exemptions.py` ->
//! `exemptions`; `outbox_helpers.py` + `outbox_poller.py` -> `store::outbox` + `bliss-outbox-worker`;
//! `jobs/*` -> `jobs`; `routes/*` -> `routes`; `db.py` + every SQL statement -> `store` (THE D-01 BOUNDARY).
//!
//! STATUS: written without a compiler; never compiled or executed.

#![allow(clippy::result_large_err)]

pub mod app;
pub mod auth;
pub mod commitment;
pub mod config;
pub mod dec;
pub mod donation_metrics;
pub mod donation_sync;
pub mod dto;
pub mod error;
pub mod exemptions;
pub mod fx;
pub mod jobs;
pub mod ledger;
pub mod logx;
pub mod middleware;
pub mod orders;
pub mod pricing;
pub mod pyval;
pub mod razorpay;
pub mod reconciliation;
pub mod renewal;
pub mod routes;
pub mod settlement;
pub mod state;
pub mod store;
pub mod timeutil;
pub mod validate;
