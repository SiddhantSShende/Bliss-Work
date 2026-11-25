//! `cmd/redrive-dead-letters`: re-apply the task events parked in `consumer_dead_letters` once their cause is fixed (for
//! example after auth-svc re-projected a missing assignee email).
//!
//! Flags (Go `flag` spelling, one or two dashes): `-apply` (default is a DRY RUN that only lists), `-consumer`
//! (default and only accepted value `task_projector`, otherwise exit 2), `-limit` (default 100). Each record is
//! re-applied through `task_projector::reapply`; success marks it resolved (`redriven`); a record whose payload was never
//! stored is counted `unrecoverable`; any failure leaves the row parked and the exit code is 1.
//!
//! STATUS: written without a compiler; never compiled or executed.

use std::process::ExitCode;
use std::sync::Arc;

use bliss_config::Env;
use bliss_db::{Db, DbConfig};
use messaging_svc::config::Config;
use messaging_svc::store::Store;
use messaging_svc::{crypto_boundary, slog, task_projector};
use serde_json::{Value, json};
use uuid::Uuid;

struct Flags {
    apply: bool,
    consumer: String,
    limit: i64,
}

/// Go `flag` parsing for the three flags: `-x`, `--x`, `-x=v`, `-x v` (a bool takes no separate value).
fn parse_flags(args: &[String]) -> Result<Flags, String> {
    let mut flags = Flags {
        apply: false,
        consumer: "task_projector".to_owned(),
        limit: 100,
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let Some(stripped) = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-')) else {
            break; // first non-flag argument stops parsing, like `flag.Parse`
        };
        if stripped.is_empty() || stripped.starts_with('-') || stripped.starts_with('=') {
            return Err(format!("bad flag syntax: {arg}"));
        }
        let (name, inline) = match stripped.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (stripped, None),
        };
        index += 1;
        let value = |index: &mut usize| -> Result<String, String> {
            match &inline {
                Some(value) => Ok(value.clone()),
                None if *index < args.len() => {
                    *index += 1;
                    Ok(args[*index - 1].clone())
                }
                None => Err(format!("flag needs an argument: -{name}")),
            }
        };
        match name {
            "apply" => {
                flags.apply = match &inline {
                    None => true,
                    Some(text) => match text.as_str() {
                        "1" | "t" | "T" | "true" | "TRUE" | "True" => true,
                        "0" | "f" | "F" | "false" | "FALSE" | "False" => false,
                        _ => return Err(format!("invalid boolean value {text:?} for -apply")),
                    },
                }
            }
            "consumer" => flags.consumer = value(&mut index)?,
            "limit" => {
                let text = value(&mut index)?;
                flags.limit = text
                    .parse()
                    .map_err(|_| format!("invalid value {text:?} for flag -limit"))?;
            }
            other => return Err(format!("flag provided but not defined: -{other}")),
        }
    }
    Ok(flags)
}

async fn run(flags: Flags) -> Result<bool, String> {
    let env = Env::from_process();
    let config = Config::from_env(&env).map_err(|error| format!("config load failed: {error}"))?;
    let cryptor = Arc::new(
        crypto_boundary::build(&config.data)
            .map_err(|error| format!("cryptor init failed: {error}"))?,
    );
    let db = Db::connect(&DbConfig::new(
        "messaging-svc-redrive",
        config.database_url.clone(),
    ))
    .await
    .map_err(|error| format!("db connect failed: {error}"))?;
    let store = Store::new(db.clone(), cryptor, None);

    let records = store
        .list_unresolved_dead_letters(&flags.consumer, flags.limit)
        .await
        .map_err(|error| format!("list dead letters failed: {error}"))?;
    slog::info(
        "dead letters found",
        &[
            ("consumer", json!(flags.consumer)),
            ("count", json!(records.len())),
            ("apply", json!(flags.apply)),
        ],
    );

    let (mut resolved, mut failed, mut unrecoverable) = (0u32, 0u32, 0u32);
    for record in &records {
        let attrs = |extra: Option<(&'static str, Value)>| -> Vec<(&'static str, Value)> {
            let mut fields = vec![
                ("id", json!(record.id)),
                ("topic", json!(record.topic)),
                ("partition", json!(record.partition)),
                ("offset", json!(record.offset)),
                ("eventId", json!(record.event_id)),
                ("type", json!(record.event_type)),
                ("reason", json!(record.reason)),
                ("attempts", json!(record.attempts)),
                ("quarantinedAt", json!(record.quarantined_at)),
            ];
            fields.extend(extra);
            fields
        };
        if record.payload.is_empty() {
            slog::warn("no stored payload; cannot re-drive from here", &attrs(None));
            unrecoverable += 1;
            continue;
        }
        if !flags.apply {
            slog::info("would re-apply", &attrs(None));
            continue;
        }
        if let Err(error) = task_projector::reapply(&store, &record.payload).await {
            slog::warn(
                "re-apply failed; leaving parked",
                &attrs(Some(("err", json!(error)))),
            );
            failed += 1;
            continue;
        }
        let resolve = match Uuid::parse_str(&record.id) {
            Ok(id) => store
                .resolve_dead_letter(id, "redriven")
                .await
                .map_err(|error| error.to_string()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(error) = resolve {
            slog::error(
                "applied but could not mark resolved; re-running is safe",
                &attrs(Some(("err", json!(error)))),
            );
            failed += 1;
            continue;
        }
        slog::info("re-applied and resolved", &attrs(None));
        resolved += 1;
    }
    slog::info(
        "done",
        &[
            ("resolved", json!(resolved)),
            ("failed", json!(failed)),
            ("unrecoverable", json!(unrecoverable)),
            ("apply", json!(flags.apply)),
        ],
    );
    db.close().await;
    Ok(failed == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flags = match parse_flags(&args) {
        Ok(flags) => flags,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    if flags.consumer != "task_projector" {
        slog::error(
            "only the task_projector consumer can be re-driven",
            &[("consumer", json!(flags.consumer))],
        );
        return ExitCode::from(2);
    }
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(run(flags)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            slog::error(&error, &[]);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| (*text).to_owned()).collect()
    }

    #[test]
    fn defaults_are_a_dry_run_of_task_projector() {
        let flags = parse_flags(&[]).unwrap();
        assert_eq!(
            (flags.apply, flags.consumer.as_str(), flags.limit),
            (false, "task_projector", 100)
        );
    }

    #[test]
    fn go_flag_spellings() {
        let flags = parse_flags(&args(&["-apply", "--limit=5", "-consumer", "other"])).unwrap();
        assert_eq!(
            (flags.apply, flags.consumer.as_str(), flags.limit),
            (true, "other", 5)
        );
        assert!(!parse_flags(&args(&["-apply=false"])).unwrap().apply);
        assert!(parse_flags(&args(&["-nope"])).is_err());
        assert!(parse_flags(&args(&["-limit", "x"])).is_err());
    }
}
