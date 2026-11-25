use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State as AxumState;
use axum::{Json, Router, routing::get};
use bliss_kafka::security::SecurityConfig;
use bliss_redis::{Redis, RedisConfig};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::watch;
use ws_gateway::delivery::{
    DEFAULT_PARK_AFTER, DeliveryConfig, park_topic_from_env, spawn_delivery,
};

#[derive(Clone)]
struct AppState {
    redis: Arc<Redis>,
    image_tag: String,
    metrics: metrics_exporter_prometheus::PrometheusHandle,
}

async fn health(AxumState(state): AxumState<AppState>) -> Json<Value> {
    Json(json!({"status":"ok","version":state.image_tag}))
}

/// Go: a 3 s Redis `Ping`; 200 `ready` or 503 `not ready` as plain text (`health.go` / `main.go`).
async fn ready(AxumState(state): AxumState<AppState>) -> (axum::http::StatusCode, &'static str) {
    match tokio::time::timeout(Duration::from_secs(3), state.redis.ping()).await {
        Ok(Ok(())) => (axum::http::StatusCode::OK, "ready"),
        _ => (axum::http::StatusCode::SERVICE_UNAVAILABLE, "not ready\n"),
    }
}

async fn metrics(
    AxumState(state): AxumState<AppState>,
) -> ([(axum::http::header::HeaderName, &'static str); 1], String) {
    (
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; version=0.0.4",
        )],
        state.metrics.render(),
    )
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(health))
        .route("/readyz", get(ready))
        .route("/metrics", get(metrics))
        .with_state(state)
}

fn healthcheck(port: u16) -> ExitCode {
    let result = (|| -> std::io::Result<bool> {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        use std::io::{Read, Write};
        stream.write_all(b"GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n")?;
        let mut response = Vec::new();
        stream.read_to_end(&mut response)?;
        Ok(response.starts_with(b"HTTP/1.1 200") || response.starts_with(b"HTTP/1.0 200"))
    })();
    if result.unwrap_or(false) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Go `slog` level text (`debug|info|warn|error`, any case) as a tracing filter; unknown falls back to info.
fn log_filter(level: &str) -> tracing_subscriber::EnvFilter {
    let level = match level.trim().to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warn" | "warning" => "warn",
        "error" => "error",
        _ => "info",
    };
    tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level))
}

async fn run() -> Result<(), String> {
    // Without a subscriber every `tracing::error!` below (parked records, retry trails) goes nowhere.
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(log_filter(&std::env::var("LOG_LEVEL").unwrap_or_default()))
        .try_init()
        .ok();
    tracing::info!(
        group = ws_gateway::route_consumer::CONSUMER_GROUP,
        "delivery-svc starting"
    );
    let port = std::env::var("DELIVERY_PORT")
        .unwrap_or_else(|_| "8090".to_owned())
        .parse::<u16>()
        .map_err(|_| "invalid DELIVERY_PORT".to_owned())?;
    let redis_url =
        ws_gateway::delivery::redis_url_from_env(std::env::var("REDIS_URL").ok().as_deref())?;
    // Go keys are hash-tagged only against a Redis Cluster, which `redis_url_from_env` refuses.
    let redis_clustered = false;
    // The authz guard's 250 ms per-command limit is a request-latency SLO and is wrong here: one outbox write
    // is a pipeline of up to 1,500 commands whose attempt budget is 5 s (Go: `persistAttemptTimeout`).
    let mut redis_config = RedisConfig::guard(redis_url);
    redis_config.connect_timeout = Duration::from_secs(1);
    redis_config.response_timeout = Duration::from_secs(5);
    let redis = Redis::open(redis_config).map_err(|error| error.to_string())?;
    let brokers = std::env::var("KAFKA_BROKERS")
        .unwrap_or_else(|_| "kafka:9092".to_owned())
        .split(',')
        .map(str::trim)
        .filter(|broker| !broker.is_empty())
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    let security = SecurityConfig::from_env(&bliss_config::Env::from_process())
        .map_err(|error| error.to_string())?;
    tracing::info!(protocol = security.protocol().name(), "kafka security");
    let internal_token = std::env::var("WS_GATEWAY_INTERNAL_TOKEN").unwrap_or_default();
    if internal_token.is_empty() {
        return Err("WS_GATEWAY_INTERNAL_TOKEN is required".to_owned());
    }
    // Pushes are signed per request. Without a key every push would be refused by a securely configured
    // gateway, so running would only look healthy while delivering nothing.
    let signing_key = match std::env::var("WS_GATEWAY_PUSH_SIGNING_KEY") {
        Ok(value) if !value.is_empty() => Some(Arc::new(
            ws_gateway::push::SigningKey::parse(&value)
                .map_err(|error| format!("push signing key misconfigured: {error}"))?,
        )),
        _ => {
            let allow_legacy = matches!(
                std::env::var("WS_GATEWAY_PUSH_ALLOW_LEGACY_AUTH").as_deref(),
                Ok("1" | "true" | "TRUE" | "True" | "t" | "T")
            );
            if !allow_legacy {
                return Err(
                    "WS_GATEWAY_PUSH_SIGNING_KEY is required - gateways reject unsigned pushes"
                        .to_owned(),
                );
            }
            tracing::warn!(
                "push: WS_GATEWAY_PUSH_SIGNING_KEY not set; using deprecated shared-token+header-only internal caller identity"
            );
            None
        }
    };
    let metrics = ws_gateway::ws_metrics::install_recorder().map_err(|error| error.to_string())?;
    ws_gateway::ws_metrics::preinit();
    let image_tag = std::env::var("IMAGE_TAG").unwrap_or_else(|_| "dev".to_owned());
    let redis_arc = Arc::new(redis);
    // Warn-only at startup (Go: 5 s ping, "redis ping failed at startup").
    match tokio::time::timeout(Duration::from_secs(5), redis_arc.ping()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(error = %error, "redis ping failed at startup"),
        Err(_) => tracing::warn!(error = "timed out", "redis ping failed at startup"),
    }
    let state = AppState {
        redis: redis_arc.clone(),
        image_tag,
        metrics,
    };
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    // `WS_FANOUT_PARK_TOPIC`: unset = default topic, set-but-empty = parking disabled.
    let park_topic = park_topic_from_env(std::env::var("WS_FANOUT_PARK_TOPIC").ok().as_deref());
    let park_after = std::env::var("WS_FANOUT_PARK_AFTER_S")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(DEFAULT_PARK_AFTER, Duration::from_secs);
    match &park_topic {
        None => {
            metrics::gauge!(ws_gateway::metrics::PARKING_ENABLED).set(0.0);
            tracing::warn!(
                "replay-outbox PARKING IS DISABLED (WS_FANOUT_PARK_TOPIC is empty): a recipient whose outbox write \
                 can never succeed will hold its partition's Kafka offset indefinitely (alert WSGatewayParkingDisabled)"
            );
        }
        Some(topic) => {
            match ws_gateway::delivery::check_park_topic(&brokers, &security, topic).await {
                Err(ws_gateway::delivery::TopicCheck::Missing) => {
                    return Err(format!(
                        "replay-outbox parking is enabled but its topic {topic} does not exist; create it \
                         (infra/kafka/create-topics.sh) or set WS_FANOUT_PARK_TOPIC= to disable parking"
                    ));
                }
                Err(ws_gateway::delivery::TopicCheck::Unverified(error)) => {
                    tracing::warn!(topic = %topic, error = %error, "could not verify the parked topic at startup; continuing");
                }
                Ok(()) => {}
            }
            metrics::gauge!(ws_gateway::metrics::PARKING_ENABLED).set(1.0);
            tracing::info!(topic = %topic, timeout_after_s = park_after.as_secs(), "replay-outbox parking enabled");
        }
    }
    let consumer = spawn_delivery(
        DeliveryConfig {
            brokers,
            security,
            redis: redis_arc,
            redis_clustered,
            internal_token,
            signing_key,
            park_topic,
            park_after,
        },
        shutdown_rx,
    )?;
    let listener = TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|error| error.to_string())?;
    // SIGTERM is what `docker stop` and Kubernetes send; Ctrl-C alone would leave the container to be killed
    // after the grace period with a record mid-retry.
    let server = axum::serve(listener, app(state)).with_graceful_shutdown(shutdown_signal());
    let server_result = server.await;
    let _ = shutdown_tx.send(true);
    let _ = consumer.await;
    server_result.map_err(|error| error.to_string())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = terminate.recv() => {}
                }
            }
            Err(_) => {
                tokio::signal::ctrl_c().await.ok();
            }
        }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await.ok();
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let port = std::env::var("DELIVERY_PORT")
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(8090);
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(port);
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("delivery-svc: {error}");
            ExitCode::FAILURE
        }
    }
}
