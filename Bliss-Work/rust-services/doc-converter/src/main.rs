//! `doc-converter` — the sandbox's entry point.
//!
//! `doc-converter`              serve on 0.0.0.0:$PORT (default 9000)
//! `doc-converter healthcheck`  exit 0 iff GET /healthz on 127.0.0.1:$PORT is a 200
//!                              (the image has no Python/curl, so the container
//!                              HEALTHCHECK runs this)

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;
use std::time::Duration;

use doc_converter::config::Config;
use doc_converter::convert::sweep_jobs;
use doc_converter::server::{App, log_line, serve};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

fn healthcheck(port: u16) -> ExitCode {
    let probe = || -> std::io::Result<bool> {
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

async fn run(cfg: Config) -> ExitCode {
    if let Err(e) = sweep_jobs(&cfg.jobs_root) {
        eprintln!(
            "doc-converter: cannot prepare {}: {e}",
            cfg.jobs_root.display()
        );
        return ExitCode::FAILURE;
    }
    let listener = match TcpListener::bind(("0.0.0.0", cfg.port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("doc-converter: cannot listen on port {}: {e}", cfg.port);
            return ExitCode::FAILURE;
        }
    };
    log_line(&format!(
        "{{\"event\":\"listening\",\"port\":{},\"concurrency\":{}}}",
        cfg.port, cfg.concurrency
    ));

    let shutdown = async {
        let (Ok(mut term), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        ) else {
            return std::future::pending::<()>().await;
        };
        tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    };
    serve(listener, App::new(cfg), shutdown).await;
    log_line("{\"event\":\"stopped\"}");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cfg = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("doc-converter: configuration error: {e}");
            return ExitCode::from(2);
        }
    };
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck(cfg.port);
    }
    match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(run(cfg)),
        Err(e) => {
            eprintln!("doc-converter: cannot start the async runtime: {e}");
            ExitCode::FAILURE
        }
    }
}
