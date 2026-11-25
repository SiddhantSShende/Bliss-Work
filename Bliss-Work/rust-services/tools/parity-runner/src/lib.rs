//! Run one controlled scenario against both implementations and diff the results.
//!
//! ```text
//!   scenario ─┬─> legacy service ─> exchange ─┐
//!             │                               ├─> redact ─> response-diff ─> report
//!             └─> Rust service   ─> exchange ─┘
//! ```
//!
//! Safety: both targets receive the SAME request. For mutating scenarios the two
//! targets must be isolated instances with their own state; the runner cannot tell
//! a production URL from a test one, so the operator is responsible for that.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use golden_capture::{Scenario, capture};
use response_diff::{DiffReport, Exchange, Redactor, Rules, Verdict, compare};
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("parsing {path}: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("scenario `{scenario}` uses profile `{profile}`, which is not in the config")]
    UnknownProfile { scenario: String, profile: String },
    #[error("rules for `{scenario}`: {source}")]
    Rules {
        scenario: String,
        source: response_diff::rules::RulesError,
    },
}

/// Where the two implementations of one profile listen.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub legacy: String,
    pub rust: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub legacy_label: String,
    pub rust_label: String,
    pub profiles: BTreeMap<String, Target>,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

fn default_timeout() -> u64 {
    180
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, RunnerError> {
        let text = std::fs::read_to_string(path).map_err(|source| RunnerError::Io {
            path: path.to_owned(),
            source,
        })?;
        serde_json::from_str(&text).map_err(|source| RunnerError::Json {
            path: path.to_owned(),
            source,
        })
    }
}

/// The outcome of one scenario: a diff report, or the reason none could be made.
#[derive(Debug, Serialize)]
pub struct Outcome {
    pub scenario: String,
    pub description: String,
    pub reports: Vec<DiffReport>,
    /// Failures that are not a response difference (connection refused, a required
    /// concurrent status never observed, ...).
    pub errors: Vec<String>,
}

impl Outcome {
    pub fn passed(&self) -> bool {
        self.errors.is_empty() && self.reports.iter().all(DiffReport::passed)
    }

    pub fn render_text(&self) -> String {
        let mut o = String::new();
        for r in &self.reports {
            o.push_str(&r.render_text());
        }
        for e in &self.errors {
            o.push_str(&format!("[ERROR] {}: {e}\n", self.scenario));
        }
        o
    }

    pub fn verdict_word(&self) -> &'static str {
        if !self.passed() {
            "FAIL"
        } else if self
            .reports
            .iter()
            .any(|r| r.verdict == Verdict::PassWithAcceptedDifferences)
        {
            "PASS*"
        } else {
            "PASS"
        }
    }
}

pub struct Runner {
    pub config: Config,
    /// Optional directory of previously captured legacy exchanges (`<scenario>.json`).
    /// When one exists the legacy service is not contacted: the Rust service is
    /// judged against the golden file.
    pub legacy_golden: Option<PathBuf>,
    /// Where to write `<scenario>.{legacy,rust}.json` for inspection.
    pub out_dir: Option<PathBuf>,
    pub redactor: Redactor,
}

impl Runner {
    pub async fn run(&self, s: &Scenario) -> Result<Outcome, RunnerError> {
        let target =
            self.config
                .profiles
                .get(&s.profile)
                .ok_or_else(|| RunnerError::UnknownProfile {
                    scenario: s.name.clone(),
                    profile: s.profile.clone(),
                })?;
        let rules = match s.rules_path() {
            Some(p) => {
                let text = std::fs::read_to_string(&p).map_err(|source| RunnerError::Io {
                    path: p.clone(),
                    source,
                })?;
                Rules::from_json(&text).map_err(|source| RunnerError::Rules {
                    scenario: s.name.clone(),
                    source,
                })?
            }
            None => Rules::default(),
        };
        let timeout = Duration::from_secs(self.config.timeout_secs);
        let mut out = Outcome {
            scenario: s.name.clone(),
            description: s.description.clone(),
            reports: vec![],
            errors: vec![],
        };

        let copies = s.concurrent.as_ref().map_or(1, |c| c.copies);
        let legacy = self
            .collect_legacy(s, target, copies, timeout, &mut out)
            .await;
        let rust = self
            .collect(
                s,
                &target.rust,
                &self.config.rust_label,
                copies,
                timeout,
                &mut out,
            )
            .await;
        let (Some(legacy), Some(rust)) = (legacy, rust) else {
            return Ok(out);
        };

        match &s.concurrent {
            None => {
                self.write(&s.name, "legacy", &legacy[0]);
                self.write(&s.name, "rust", &rust[0]);
                out.reports.push(compare(&legacy[0], &rust[0], &rules));
            }
            Some(c) => {
                for status in &c.require_statuses {
                    let pick =
                        |v: &[Exchange]| v.iter().find(|e| e.response.status == *status).cloned();
                    match (pick(&legacy), pick(&rust)) {
                        (Some(l), Some(r)) => {
                            self.write(&format!("{}-{status}", s.name), "legacy", &l);
                            self.write(&format!("{}-{status}", s.name), "rust", &r);
                            let mut rep = compare(&l, &r, &rules);
                            rep.scenario = format!("{} [status {status}]", s.name);
                            out.reports.push(rep);
                        }
                        (l, r) => out.errors.push(format!(
                            "required status {status} not observed (legacy: {}, rust: {}); legacy saw {:?}, rust saw {:?}",
                            if l.is_some() { "seen" } else { "MISSING" },
                            if r.is_some() { "seen" } else { "MISSING" },
                            statuses(&legacy),
                            statuses(&rust)
                        )),
                    }
                }
            }
        }
        Ok(out)
    }

    async fn collect_legacy(
        &self,
        s: &Scenario,
        target: &Target,
        copies: usize,
        timeout: Duration,
        out: &mut Outcome,
    ) -> Option<Vec<Exchange>> {
        // Concurrent scenarios depend on a race and are only meaningful live.
        if let (Some(dir), None) = (&self.legacy_golden, &s.concurrent) {
            let path = dir.join(format!("{}.json", s.name));
            if path.is_file() {
                let loaded = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| serde_json::from_str::<Exchange>(&t).map_err(|e| e.to_string()));
                return match loaded {
                    Ok(mut ex) => {
                        self.redactor.apply(&mut ex);
                        Some(vec![ex])
                    }
                    Err(e) => {
                        out.errors.push(format!("golden {}: {e}", path.display()));
                        None
                    }
                };
            }
        }
        self.collect(
            s,
            &target.legacy,
            &self.config.legacy_label,
            copies,
            timeout,
            out,
        )
        .await
    }

    async fn collect(
        &self,
        s: &Scenario,
        base: &str,
        label: &str,
        copies: usize,
        timeout: Duration,
        out: &mut Outcome,
    ) -> Option<Vec<Exchange>> {
        // All copies are in flight at once (a no-op distinction when copies == 1).
        let handles: Vec<_> = (0..copies)
            .map(|_| {
                let (s, base, label) = (s.clone(), base.to_owned(), label.to_owned());
                tokio::spawn(async move { capture(&s, &base, &label, timeout).await })
            })
            .collect();
        let mut exchanges = Vec::new();
        for h in handles {
            match h.await {
                Ok(Ok(mut ex)) => {
                    self.redactor.apply(&mut ex);
                    exchanges.push(ex);
                }
                Ok(Err(e)) => out.errors.push(e.to_string()),
                Err(e) => out.errors.push(format!("capture task failed: {e}")),
            }
        }
        if exchanges.is_empty() {
            None
        } else {
            Some(exchanges)
        }
    }

    fn write(&self, name: &str, side: &str, ex: &Exchange) {
        if let Some(dir) = &self.out_dir {
            let _ = std::fs::create_dir_all(dir);
            if let Ok(json) = serde_json::to_string_pretty(ex) {
                let _ = std::fs::write(dir.join(format!("{name}.{side}.json")), json + "\n");
            }
        }
    }
}

fn statuses(v: &[Exchange]) -> Vec<u16> {
    let mut s: Vec<u16> = v.iter().map(|e| e.response.status).collect();
    s.sort_unstable();
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A server that answers every request with `reply`.
    async fn server(reply: &'static str) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = l.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut b = [0u8; 4096];
                    let _ = s.read(&mut b).await;
                    let _ = s.write_all(reply.as_bytes()).await;
                });
            }
        });
        addr
    }

    fn runner(legacy: &str, rust: &str) -> Runner {
        let mut profiles = BTreeMap::new();
        profiles.insert(
            "default".to_owned(),
            Target {
                legacy: legacy.to_owned(),
                rust: rust.to_owned(),
            },
        );
        Runner {
            config: Config {
                legacy_label: "legacy".into(),
                rust_label: "rust".into(),
                profiles,
                timeout_secs: 5,
            },
            legacy_golden: None,
            out_dir: None,
            redactor: Redactor::default(),
        }
    }

    fn scenario(dir: &Path, json: &str) -> Scenario {
        let p = dir.join("s.json");
        std::fs::write(&p, json).unwrap();
        Scenario::load(&p).unwrap()
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
    const OK2: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nxx";
    const BUSY: &str = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n";

    #[tokio::test]
    async fn identical_behaviour_passes() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(
            d.path(),
            r#"{"name":"same","request":{"target":"/healthz"}}"#,
        );
        let r = runner(&server(OK).await, &server(OK).await);
        let o = r.run(&s).await.unwrap();
        assert!(o.passed(), "{}", o.render_text());
        assert_eq!(o.verdict_word(), "PASS");
    }

    #[tokio::test]
    async fn a_body_difference_fails_with_a_useful_report() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(d.path(), r#"{"name":"diff","request":{}}"#);
        let o = runner(&server(OK).await, &server(OK2).await)
            .run(&s)
            .await
            .unwrap();
        assert!(!o.passed());
        assert!(
            o.render_text().contains("body differs at byte 0"),
            "{}",
            o.render_text()
        );
    }

    #[tokio::test]
    async fn an_unreachable_implementation_is_an_error_not_a_pass() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(d.path(), r#"{"name":"down","request":{}}"#);
        let o = runner(&server(OK).await, "http://127.0.0.1:1")
            .run(&s)
            .await
            .unwrap();
        assert!(!o.passed() && !o.errors.is_empty());
    }

    #[tokio::test]
    async fn offline_mode_judges_rust_against_the_stored_golden() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(d.path(), r#"{"name":"g","request":{}}"#);
        // Capture a golden from one server, then judge a different server against it.
        let golden_dir = d.path().join("golden");
        std::fs::create_dir(&golden_dir).unwrap();
        let ex = capture(&s, &server(OK).await, "py", Duration::from_secs(5))
            .await
            .unwrap();
        std::fs::write(
            golden_dir.join("g.json"),
            serde_json::to_string(&ex).unwrap(),
        )
        .unwrap();

        let mut r = runner("http://127.0.0.1:1", &server(OK).await); // legacy URL is unreachable on purpose
        r.legacy_golden = Some(golden_dir.clone());
        assert!(r.run(&s).await.unwrap().passed());
        let mut r = runner("http://127.0.0.1:1", &server(OK2).await);
        r.legacy_golden = Some(golden_dir);
        assert!(!r.run(&s).await.unwrap().passed());
    }

    #[tokio::test]
    async fn unknown_profile_is_rejected() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(d.path(), r#"{"name":"p","profile":"nope","request":{}}"#);
        let e = runner("http://a:1", "http://b:1")
            .run(&s)
            .await
            .unwrap_err();
        assert!(matches!(e, RunnerError::UnknownProfile { .. }));
    }

    #[tokio::test]
    async fn concurrent_scenarios_require_each_status_on_both_sides() {
        let d = tempfile::tempdir().unwrap();
        let s = scenario(
            d.path(),
            r#"{"name":"c","concurrent":{"copies":2,"require_statuses":[200,503]},"request":{}}"#,
        );
        // Both servers only ever say 200: the required 503 is never observed.
        let o = runner(&server(OK).await, &server(OK).await)
            .run(&s)
            .await
            .unwrap();
        assert!(!o.passed());
        assert!(
            o.errors.iter().any(|e| e.contains("required status 503")),
            "{:?}",
            o.errors
        );
        // A server that always says busy satisfies 503 but not 200.
        let o = runner(&server(BUSY).await, &server(BUSY).await)
            .run(&s)
            .await
            .unwrap();
        assert!(o.errors.iter().any(|e| e.contains("required status 200")));
    }

    #[tokio::test]
    async fn pinned_difference_is_reported_as_pass_with_accepted_differences() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            d.path().join("rules.json"),
            r#"{"status":{"accepted_differences":[{"legacy":200,"rust":503,"reason":"test"}]}}"#,
        )
        .unwrap();
        let s = scenario(
            d.path(),
            r#"{"name":"acc","rules":"rules.json","request":{}}"#,
        );
        let o = runner(&server(OK).await, &server(BUSY).await)
            .run(&s)
            .await
            .unwrap();
        assert!(o.passed());
        assert_eq!(o.verdict_word(), "PASS*");
    }
}
