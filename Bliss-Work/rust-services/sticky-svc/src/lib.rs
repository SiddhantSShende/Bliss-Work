// `docs::openapi` is one large `json!` literal; the macro recurses per token.
#![recursion_limit = "1024"]

pub mod app;
pub mod config;
pub mod docs;
pub mod domain;
pub mod http_size;
pub mod maintenance;
pub mod middleware;
pub mod structlog_layer;
pub mod trace;
pub mod workers;
