//! Liveness: file heartbeats, the port of `app/healthcheck.py`.
//!
//! Each consumer touches `/tmp/email-worker-health/<component>.heartbeat` after every poll; the container
//! HEALTHCHECK (`email-worker healthcheck`) is healthy iff PID 1 is this binary and BOTH files are younger than
//! 180 s (a relay poll can include a ~100 s SMTP retry chain). The legacy check matched `-m app` in PID 1's
//! command line; here it is "argv[0] of PID 1 is named `email-worker`".
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const HEARTBEAT_DIR: &str = "/tmp/email-worker-health";
pub const COMPONENTS: [&str; 2] = ["invite", "relay"];
pub const HEARTBEAT_MAX_AGE: Duration = Duration::from_secs(180);

#[derive(Clone, Debug)]
pub struct Heartbeats {
    dir: PathBuf,
}

impl Default for Heartbeats {
    fn default() -> Self {
        Self {
            dir: PathBuf::from(HEARTBEAT_DIR),
        }
    }
}

impl Heartbeats {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Startup: create the directory and delete stale files so a restart starts unhealthy until both polled.
    pub fn reset(&self) {
        let _ = std::fs::create_dir_all(&self.dir);
        for c in COMPONENTS {
            let _ = std::fs::remove_file(self.dir.join(format!("{c}.heartbeat")));
        }
    }

    /// Touch (create or update the mtime of) a component's heartbeat. Best effort, like `Path.touch`.
    pub fn record(&self, component: &str) {
        if !COMPONENTS.contains(&component) {
            tracing::error!(component, "unknown email-worker heartbeat component");
            return;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let path = self.dir.join(format!("{component}.heartbeat"));
        if let Ok(f) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(path)
        {
            let _ = f.set_modified(SystemTime::now());
        }
    }
}

/// `is_healthy`. `pid1_cmdline` is the raw `/proc/1/cmdline` (NUL separated).
pub fn is_healthy(dir: &Path, now: SystemTime, pid1_cmdline: Option<&[u8]>) -> bool {
    let Some(cmdline) = pid1_cmdline else {
        return false;
    };
    let argv0 = cmdline.split(|b| *b == 0).next().unwrap_or(&[]);
    let argv0 = String::from_utf8_lossy(argv0);
    if Path::new(argv0.as_ref())
        .file_name()
        .and_then(|n| n.to_str())
        != Some("email-worker")
    {
        return false;
    }
    for c in COMPONENTS {
        let Ok(modified) =
            std::fs::metadata(dir.join(format!("{c}.heartbeat"))).and_then(|m| m.modified())
        else {
            return false;
        };
        match now.duration_since(modified) {
            Ok(age) if age <= HEARTBEAT_MAX_AGE => {}
            _ => return false, // too old, or in the future (age < 0)
        }
    }
    true
}

/// The container HEALTHCHECK entry point.
pub fn is_healthy_now() -> bool {
    let cmdline = std::fs::read("/proc/1/cmdline").ok();
    is_healthy(
        Path::new(HEARTBEAT_DIR),
        SystemTime::now(),
        cmdline.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "email-worker-health-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn healthy_only_when_both_components_are_fresh_and_pid1_is_the_worker() {
        let d = tmpdir("a");
        let hb = Heartbeats::in_dir(&d);
        hb.reset();
        let cmd = b"/app/email-worker\0";
        assert!(
            !is_healthy(&d, SystemTime::now(), Some(cmd)),
            "no files yet"
        );
        hb.record("invite");
        assert!(
            !is_healthy(&d, SystemTime::now(), Some(cmd)),
            "relay missing"
        );
        hb.record("relay");
        assert!(is_healthy(&d, SystemTime::now(), Some(cmd)));
        assert!(
            !is_healthy(&d, SystemTime::now() + Duration::from_secs(181), Some(cmd)),
            "stale"
        );
        assert!(
            !is_healthy(&d, SystemTime::now(), Some(b"/usr/bin/python\0-m\0app\0")),
            "not the worker"
        );
        assert!(!is_healthy(&d, SystemTime::now(), None));
        let _ = std::fs::remove_dir_all(&d);
    }
}
