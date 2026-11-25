//! `golden-capture run`: execute scenarios against a running service and write one
//! redacted golden file per scenario.
//!
//! ```text
//! golden-capture run --scenarios doc-converter/tests/parity/scenarios \
//!     --base-url http://127.0.0.1:19000 --implementation python-doc-converter \
//!     --out doc-converter/tests/parity/golden/python
//! ```

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use golden_capture::{Scenario, capture};
use response_diff::Redactor;

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run scenarios against a service and record the exchanges.
    Run {
        /// Directory of scenario `*.json` files.
        #[arg(long)]
        scenarios: PathBuf,
        /// `http://host:port` of the running service. Must be an ISOLATED instance.
        #[arg(long)]
        base_url: String,
        /// Label stored in each golden file, e.g. `python-doc-converter@sha256:...`.
        #[arg(long)]
        implementation: String,
        #[arg(long)]
        out: PathBuf,
        /// Only run scenarios whose profile equals this (default: `default`).
        #[arg(long, default_value = "default")]
        profile: String,
        /// Only run the named scenario.
        #[arg(long)]
        only: Option<String>,
        #[arg(long, default_value_t = 180)]
        timeout_secs: u64,
    },
}

async fn run(cli: Cli) -> Result<()> {
    let Cmd::Run {
        scenarios,
        base_url,
        implementation,
        out,
        profile,
        only,
        timeout_secs,
    } = cli.cmd;
    std::fs::create_dir_all(&out).with_context(|| format!("creating {}", out.display()))?;
    let redactor = Redactor::default();
    let mut written = 0usize;
    for s in Scenario::load_dir(&scenarios)? {
        if s.profile != profile || only.as_deref().is_some_and(|o| o != s.name) {
            continue;
        }
        if s.concurrent.is_some() {
            println!(
                "skipped  {:<40} (concurrent scenarios depend on a race; judged live by parity-runner)",
                s.name
            );
            continue;
        }
        let mut ex = capture(
            &s,
            &base_url,
            &implementation,
            Duration::from_secs(timeout_secs),
        )
        .await?;
        redactor.apply(&mut ex);
        let path = out.join(format!("{}.json", s.name));
        std::fs::write(&path, serde_json::to_string_pretty(&ex)? + "\n")
            .with_context(|| format!("writing {}", path.display()))?;
        println!(
            "captured {:<40} -> {} {}",
            s.name,
            ex.response.status,
            path.display()
        );
        written += 1;
    }
    anyhow::ensure!(
        written > 0,
        "no scenarios matched profile `{profile}` in {}",
        scenarios.display()
    );
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("golden-capture: {e:#}");
            ExitCode::from(2)
        }
    }
}
