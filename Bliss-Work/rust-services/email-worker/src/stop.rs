//! Cooperative shutdown: the legacy `asyncio.Event` `_stop` plus `_sleep_or_stop`.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::time::Duration;

use tokio::sync::watch;

#[derive(Clone)]
pub struct Stop {
    rx: watch::Receiver<bool>,
}

pub struct StopTrigger {
    tx: watch::Sender<bool>,
}

impl StopTrigger {
    pub fn stop(&self) {
        let _ = self.tx.send(true);
    }
}

pub fn channel() -> (StopTrigger, Stop) {
    let (tx, rx) = watch::channel(false);
    (StopTrigger { tx }, Stop { rx })
}

impl Stop {
    pub fn is_stopped(&self) -> bool {
        *self.rx.borrow()
    }

    /// Sleep for `delay`, returning early when stop is requested (`_sleep_or_stop`).
    pub async fn sleep_or_stop(&self, delay: Duration) {
        let mut rx = self.rx.clone();
        if *rx.borrow() {
            return;
        }
        let _ = tokio::time::timeout(delay, async {
            while rx.changed().await.is_ok() {
                if *rx.borrow() {
                    return;
                }
            }
            // The sender is gone: nothing can stop us any more; do not busy-loop, just wait out the delay.
            std::future::pending::<()>().await;
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn sleep_returns_early_on_stop() {
        let (trigger, stop) = channel();
        let s2 = stop.clone();
        let handle = tokio::spawn(async move {
            s2.sleep_or_stop(Duration::from_secs(60)).await;
            s2.is_stopped()
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        trigger.stop();
        assert!(handle.await.unwrap_or(false));
    }
}
