//! `response-diff`: compare two recorded exchanges (or two directories of them).
//!
//! ```text
//! response-diff --legacy golden/python/health.json --rust out/rust/health.json --rules rules.json
//! response-diff --legacy golden/python/ --rust out/rust/ --rules rules.json --format json
//! ```
//!
//! Exit status: 0 every comparison passed (possibly with pinned, accepted
//! differences), 1 at least one comparison failed, 2 usage or I/O error.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, ValueEnum};
use response_diff::{DiffReport, Exchange, Redactor, Rules, compare};

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Reference (Go/Python) recording: a file, or a directory of `*.json` files.
    #[arg(long)]
    legacy: PathBuf,
    /// Rust recording, same shape as `--legacy`; directory entries are paired by file name.
    #[arg(long)]
    rust: PathBuf,
    /// Equivalence rules (JSON). Without it the comparison is exact.
    #[arg(long)]
    rules: Option<PathBuf>,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
}

fn load(path: &Path) -> Result<Exchange> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}

fn pairs(legacy: &Path, rust: &Path) -> Result<Vec<(PathBuf, PathBuf)>> {
    if legacy.is_file() && rust.is_file() {
        return Ok(vec![(legacy.to_owned(), rust.to_owned())]);
    }
    if !(legacy.is_dir() && rust.is_dir()) {
        bail!("--legacy and --rust must both be files or both be directories");
    }
    let mut out = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(legacy)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "json") {
            let counterpart = rust.join(e.file_name());
            if !counterpart.is_file() {
                bail!("{} has no counterpart in {}", p.display(), rust.display());
            }
            out.push((p, counterpart));
        }
    }
    if out.is_empty() {
        bail!("no *.json recordings found in {}", legacy.display());
    }
    Ok(out)
}

fn run(args: Args) -> Result<bool> {
    let rules = match &args.rules {
        Some(p) => Rules::from_json(
            &std::fs::read_to_string(p).with_context(|| format!("reading {}", p.display()))?,
        )?,
        None => Rules::default(),
    };
    let redactor = Redactor::default();
    let mut reports: Vec<DiffReport> = Vec::new();
    for (l, r) in pairs(&args.legacy, &args.rust)? {
        let (mut le, mut re) = (load(&l)?, load(&r)?);
        redactor.apply(&mut le);
        redactor.apply(&mut re);
        reports.push(compare(&le, &re, &rules));
    }
    match args.format {
        Format::Text => {
            for r in &reports {
                print!("{}", r.render_text());
            }
            let failed = reports.iter().filter(|r| !r.passed()).count();
            println!("{} compared, {} failed", reports.len(), failed);
        }
        Format::Json => println!("{}", serde_json::to_string_pretty(&reports)?),
    }
    Ok(reports.iter().all(DiffReport::passed))
}

fn main() -> ExitCode {
    match run(Args::parse()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("response-diff: {e:#}");
            ExitCode::from(2)
        }
    }
}
