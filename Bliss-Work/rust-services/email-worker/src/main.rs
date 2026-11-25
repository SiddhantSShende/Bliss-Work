//! `email-worker`              run both consumers
//! `email-worker healthcheck`  exit 0 iff both heartbeat files are fresh (the container HEALTHCHECK; the legacy
//!                             `python -m app.healthcheck`)
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::process::ExitCode;

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return if email_worker::health::is_healthy_now() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => match runtime.block_on(email_worker::runtime::run()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("email-worker: startup/runtime failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("email-worker: runtime initialization failed: {error}");
            ExitCode::FAILURE
        }
    }
}
