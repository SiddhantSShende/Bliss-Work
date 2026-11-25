//! Process shutdown signal for the gateway (audit finding F-ws-01).
//!
//! `docker stop` / Kubernetes send **SIGTERM**; a terminal sends SIGINT. The gateway used to wait for Ctrl-C (SIGINT) only, so a
//! container stop skipped the graceful path (sockets closed, presence withdrawn, outbox flushed) and was SIGKILLed after the grace
//! period. This future completes on EITHER signal.
//!
//! The SIGTERM handler is registered when [`shutdown_signal`] is CALLED, not when the future is first polled, so there is no window
//! in which a signal arriving between "decided to listen" and "started listening" takes the default action (terminate).

use std::future::Future;

/// Completes when the process receives SIGTERM or SIGINT (Ctrl-C). If the SIGTERM handler cannot be installed it falls back to
/// SIGINT alone, as before. Must be called inside a Tokio runtime.
pub fn shutdown_signal() -> impl Future<Output = ()> + Send + 'static {
    #[cfg(unix)]
    let terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    async move {
        #[cfg(unix)]
        {
            match terminate {
                Some(mut terminate) => {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = terminate.recv() => {}
                    }
                }
                None => {
                    tokio::signal::ctrl_c().await.ok();
                }
            }
        }
        #[cfg(not(unix))]
        {
            tokio::signal::ctrl_c().await.ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// ONE sequential test, on purpose: signals are process-wide, so two tests that each register a listener and one of which
    /// sends SIGTERM would wake each other (the second listener would see the first test's signal).
    ///
    /// Sends the test process a real SIGTERM (via `kill`; `unsafe` is forbidden in this workspace). The handler is already
    /// installed because `shutdown_signal()` registers eagerly, so the default "terminate the process" action cannot fire.
    #[cfg(unix)]
    #[tokio::test]
    async fn pending_until_a_real_sigterm_arrives_then_completes() {
        let mut shutdown = Box::pin(shutdown_signal());
        // No signal yet: the future must stay pending (a shutdown future that returns at once would stop the server at boot).
        assert!(
            tokio::time::timeout(Duration::from_millis(200), &mut shutdown)
                .await
                .is_err()
        );
        let status = std::process::Command::new("kill")
            .args(["-TERM", &std::process::id().to_string()])
            .status()
            .expect("kill is available");
        assert!(status.success());
        tokio::time::timeout(Duration::from_secs(5), shutdown)
            .await
            .expect("SIGTERM must complete the shutdown future");
    }
}
