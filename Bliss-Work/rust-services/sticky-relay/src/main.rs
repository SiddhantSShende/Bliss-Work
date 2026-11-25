//! sticky-relay
//!
//! `sticky-relay`              run the watchdog
//! `sticky-relay healthcheck`  exit 0 iff GET /healthz on 127.0.0.1:$METRICS_PORT is a 200 (the
//!                             runtime image has no wget/curl, so the container HEALTHCHECK runs
//!                             this)

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use bliss_config::{Env, go};
use bliss_kafka::security::SecurityConfig;
use bliss_observability::log::Logger;
use serde_json::json;
use sticky_relay::config::Config;
use sticky_relay::emit::Emitter;
use sticky_relay::health;
use sticky_relay::metrics::Metrics;
use sticky_relay::pins::Client;
use sticky_relay::relay::{Relay, Shutdown, shutdown_channel};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::{Instant, MissedTickBehavior, interval_at};

fn healthcheck(port: &str) -> ExitCode {
    let probe = || -> std::io::Result<bool> {
        let port: u16 = port
            .parse()
            .map_err(|_| std::io::Error::other("bad port"))?;
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
        s.set_read_timeout(Some(Duration::from_secs(2)))?;
        s.set_write_timeout(Some(Duration::from_secs(2)))?;
        s.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")?;
        let mut head = [0u8; 12];
        s.read_exact(&mut head)?;
        Ok(&head == b"HTTP/1.1 200")
    };
    if probe().unwrap_or(false) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn wait_for_signal(tx: tokio::sync::watch::Sender<bool>) {
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        return;
    };
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    let _ = tx.send(true);
}

async fn run(env: Env) -> ExitCode {
    let cfg = Config::load(&env);
    // An unparseable level (or a config error) means INFO, like the Go service.
    let threshold = cfg.as_ref().map_or(0, Config::log_threshold);
    let log = Logger::slog(threshold);
    let cfg = match cfg {
        Ok(c) => c,
        Err(e) => {
            log.error("config error", &[("error", json!(e.to_string()))]);
            return ExitCode::FAILURE;
        }
    };
    if !cfg.ignored.is_empty() {
        // New visibility, same behaviour: the Go service ignored these silently.
        log.warn(
            "config_value_ignored",
            &[
                ("variables", json!(cfg.ignored)),
                ("using", json!("defaults")),
            ],
        );
    }

    // Kafka connection security is resolved and checked BEFORE any client is built: a protocol
    // that names SASL with no credentials must fail loudly here, not silently degrade.
    let security = match SecurityConfig::from_env(&env) {
        Ok(s) => s,
        Err(e) => {
            log.error(
                "kafka security config invalid",
                &[("error", json!(e.to_string()))],
            );
            return ExitCode::FAILURE;
        }
    };

    let metrics = Arc::new(Metrics::new());
    let (stop_tx, shutdown) = shutdown_channel();
    tokio::spawn(wait_for_signal(stop_tx));

    {
        let (metrics, shutdown, log, port) = (
            Arc::clone(&metrics),
            shutdown.clone(),
            log.clone(),
            cfg.metrics_port.clone(),
        );
        tokio::spawn(async move {
            match health::bind(&port).await {
                Ok(listener) => health::serve(listener, metrics, shutdown).await,
                Err(e) => log.warn("health_server_stopped", &[("error", json!(e))]),
            }
        });
    }

    log.info(
        "sticky_relay_started",
        &[
            (
                "sweep_interval",
                json!(go::format_duration(cfg.sweep_interval)),
            ),
            ("stale_after", json!(go::format_duration(cfg.stale_after))),
            ("batch_limit", json!(cfg.batch_limit)),
            ("dry_run", json!(cfg.dry_run)),
        ],
    );

    let client = Client::new(&cfg.sticky_base, &cfg.internal_token);
    let emitter = Emitter::new(cfg.kafka_brokers.clone(), security, cfg.dry_run);
    let mut relay = Relay::new(
        cfg.stale_after,
        cfg.batch_limit,
        client,
        emitter,
        log.clone(),
        Arc::clone(&metrics),
    );

    // Like Go's time.Ticker: the first tick is one interval away; a slow sweep drops the ticks it
    // missed rather than running a burst to catch up.
    let mut ticker = interval_at(Instant::now() + cfg.sweep_interval, cfg.sweep_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut shutdown: Shutdown = shutdown;
    loop {
        tokio::select! {
            () = shutdown.cancelled() => {
                log.info("sticky_relay_stopped", &[]);
                return ExitCode::SUCCESS;
            }
            _ = ticker.tick() => relay.run_sweep(&mut shutdown).await,
        }
    }
}

fn main() -> ExitCode {
    let env = Env::from_process();
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(
            env.get("METRICS_PORT")
                .filter(|p| !p.is_empty())
                .unwrap_or("8010"),
        );
    }
    match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(run(env)),
        Err(e) => {
            eprintln!("sticky-relay: cannot start the async runtime: {e}");
            ExitCode::FAILURE
        }
    }
}
