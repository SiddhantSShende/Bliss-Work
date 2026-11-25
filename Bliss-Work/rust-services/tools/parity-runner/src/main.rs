//! `parity-runner`: execute scenarios against the legacy and Rust services and diff.
//!
//! ```text
//! parity-runner --scenarios doc-converter/tests/parity/scenarios \
//!               --config   .parity-out/parity.json \
//!               --out      .parity-out/doc-converter
//! ```
//!
//! Writes `<out>/<scenario>.{legacy,rust}.json`, `<out>/summary.json` and
//! `<out>/summary.txt`. Exit status: 0 all scenarios passed (possibly with pinned,
//! accepted differences), 1 at least one failed or errored, 2 usage/I/O error.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Parser;
use golden_capture::Scenario;
use parity_runner::{Config, Outcome, Runner};
use response_diff::Redactor;

#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[arg(long)]
    scenarios: PathBuf,
    #[arg(long)]
    config: PathBuf,
    #[arg(long)]
    out: PathBuf,
    /// Judge the Rust service against stored legacy exchanges instead of a live legacy service.
    #[arg(long)]
    legacy_golden: Option<PathBuf>,
    /// Only run scenarios of this profile.
    #[arg(long)]
    profile: Option<String>,
    /// Only run the named scenario.
    #[arg(long)]
    only: Option<String>,
}

async fn run(args: Args) -> Result<bool> {
    let config = Config::load(&args.config)?;
    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("creating {}", args.out.display()))?;
    let runner = Runner {
        config,
        legacy_golden: args.legacy_golden,
        out_dir: Some(args.out.clone()),
        redactor: Redactor::default(),
    };

    let mut outcomes: Vec<Outcome> = Vec::new();
    for s in Scenario::load_dir(&args.scenarios)? {
        if args.profile.as_deref().is_some_and(|p| p != s.profile)
            || args.only.as_deref().is_some_and(|o| o != s.name)
        {
            continue;
        }
        outcomes.push(runner.run(&s).await?);
    }
    anyhow::ensure!(
        !outcomes.is_empty(),
        "no scenarios selected in {}",
        args.scenarios.display()
    );

    let mut text = String::new();
    for o in &outcomes {
        text.push_str(&o.render_text());
    }
    let failed = outcomes.iter().filter(|o| !o.passed()).count();
    let accepted = outcomes
        .iter()
        .filter(|o| o.verdict_word() == "PASS*")
        .count();
    text.push_str(&format!(
        "\n{} scenarios: {} passed ({} with accepted differences), {} failed\n",
        outcomes.len(),
        outcomes.len() - failed,
        accepted,
        failed
    ));
    print!("{text}");
    std::fs::write(args.out.join("summary.txt"), &text)?;
    std::fs::write(
        args.out.join("summary.json"),
        serde_json::to_string_pretty(&outcomes)? + "\n",
    )?;
    Ok(failed == 0)
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("parity-runner: {e:#}");
            ExitCode::from(2)
        }
    }
}
