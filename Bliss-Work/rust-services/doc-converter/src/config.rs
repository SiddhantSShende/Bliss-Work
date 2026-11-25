//! Tunables, all env-overridable, with the same names and defaults as the Python
//! service (`services/doc-converter/app/config.py`).
//!
//! THE NUMBERS BELOW ARE SAFETY CEILINGS, NOT PRODUCT LIMITS. None of them hides an
//! Open button: a document that trips one simply ends in the Download fallback.
//! They were derived from a measurement run (2026-10-07, Debian trixie / LibreOffice
//! 25.2, container with 2 CPUs); see services/doc-converter/README.md. Re-measure
//! before raising any of them.

use std::path::PathBuf;

use crate::pyquirks::py_int;

pub const MB: u64 = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Input is the existing 100 MiB upload cap, so no NEW product limit is introduced.
    pub max_input_bytes: u64,
    pub max_output_bytes: u64,
    /// Wall-clock budget for one LibreOffice run; the process GROUP is killed after it.
    pub timeout_seconds: u64,
    /// Concurrent LibreOffice jobs. A full converter answers 503 `busy` immediately.
    pub concurrency: usize,
    /// ZIP pre-check (OOXML): read from the central directory, nothing is inflated.
    pub zip_max_uncompressed: u64,
    pub zip_max_ratio: u64,
    pub zip_max_entries: u64,
    /// Spreadsheet artifact caps (display safety, not Open-hiding).
    pub sheet_max_sheets: usize,
    pub sheet_max_rows: usize,
    pub sheet_max_cols: usize,
    pub sheet_max_bytes: usize,
    /// rlimits on the LibreOffice child (0 disables one). RLIMIT_NPROC is OFF by
    /// default, deliberately: it counts processes per REAL UID across the whole
    /// host, and every BlissWork service runs as uid 10001, so other services'
    /// threads ate its budget ("Cannot fork"). Compose `pids_limit` bounds it instead.
    pub rlimit_fsize: u64,
    pub rlimit_nproc: u64,
    pub rlimit_nofile: u64,
    pub rlimit_as: u64,
    pub jobs_root: PathBuf,
    pub profile_template: PathBuf,
    pub soffice: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// Build from any key lookup (tests pass a map; production passes the environment).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        // Python: `int(raw) if raw not in (None, "") else default`.
        let num = |name: &str, default: u64| -> Result<u64, ConfigError> {
            match get(name) {
                None => Ok(default),
                Some(raw) if raw.is_empty() => Ok(default),
                Some(raw) => py_int(&raw)
                    .and_then(|v| u64::try_from(v).ok())
                    .ok_or_else(|| {
                        ConfigError(format!("{name}={raw:?} is not a non-negative integer"))
                    }),
            }
        };
        let size = |name: &str, default: u64| -> Result<usize, ConfigError> {
            usize::try_from(num(name, default)?)
                .map_err(|_| ConfigError(format!("{name} is too large")))
        };
        let text = |name: &str, default: &str| get(name).unwrap_or_else(|| default.to_owned());
        let port = num("PORT", 9000)?;

        Ok(Self {
            max_input_bytes: num("CONVERT_MAX_INPUT_BYTES", 100 * MB)?,
            max_output_bytes: num("CONVERT_MAX_OUTPUT_BYTES", 100 * MB)?,
            timeout_seconds: num("CONVERT_TIMEOUT_SECONDS", 90)?,
            concurrency: size("CONVERT_CONCURRENCY", 2)?,
            zip_max_uncompressed: num("CONVERT_ZIP_MAX_UNCOMPRESSED", 1024 * MB)?,
            zip_max_ratio: num("CONVERT_ZIP_MAX_RATIO", 200)?,
            zip_max_entries: num("CONVERT_ZIP_MAX_ENTRIES", 20_000)?,
            sheet_max_sheets: size("CONVERT_SHEET_MAX_SHEETS", 64)?,
            sheet_max_rows: size("CONVERT_SHEET_MAX_ROWS", 5000)?,
            sheet_max_cols: size("CONVERT_SHEET_MAX_COLS", 200)?,
            sheet_max_bytes: size("CONVERT_SHEET_MAX_BYTES", 8 * MB)?,
            rlimit_fsize: num("CONVERT_RLIMIT_FSIZE", 512 * MB)?,
            rlimit_nproc: num("CONVERT_RLIMIT_NPROC", 0)?,
            rlimit_nofile: num("CONVERT_RLIMIT_NOFILE", 2048)?,
            rlimit_as: num("CONVERT_RLIMIT_AS", 0)?,
            jobs_root: PathBuf::from(text("CONVERT_JOBS_ROOT", "/tmp/jobs")),
            profile_template: PathBuf::from(text(
                "CONVERT_PROFILE_TEMPLATE",
                "/opt/profile-template",
            )),
            soffice: text("CONVERT_SOFFICE", "soffice"),
            port: u16::try_from(port)
                .map_err(|_| ConfigError(format!("PORT={port} is out of range")))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_are_the_python_defaults() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.max_input_bytes, 104_857_600);
        assert_eq!(c.max_output_bytes, 104_857_600);
        assert_eq!((c.timeout_seconds, c.concurrency, c.port), (90, 2, 9000));
        assert_eq!(
            (c.zip_max_uncompressed, c.zip_max_ratio, c.zip_max_entries),
            (1_073_741_824, 200, 20_000)
        );
        assert_eq!(
            (
                c.sheet_max_sheets,
                c.sheet_max_rows,
                c.sheet_max_cols,
                c.sheet_max_bytes
            ),
            (64, 5000, 200, 8_388_608)
        );
        assert_eq!(
            (c.rlimit_fsize, c.rlimit_nproc, c.rlimit_nofile, c.rlimit_as),
            (536_870_912, 0, 2048, 0)
        );
        assert_eq!(c.jobs_root, PathBuf::from("/tmp/jobs"));
        assert_eq!(c.profile_template, PathBuf::from("/opt/profile-template"));
        assert_eq!(c.soffice, "soffice");
    }

    #[test]
    fn overrides_apply_and_empty_means_default() {
        let c = cfg(&[
            ("CONVERT_CONCURRENCY", "1"),
            ("CONVERT_TIMEOUT_SECONDS", " 7 "),
            ("CONVERT_MAX_OUTPUT_BYTES", "200"),
            ("PORT", ""),
        ])
        .unwrap();
        assert_eq!(
            (c.concurrency, c.timeout_seconds, c.max_output_bytes, c.port),
            (1, 7, 200, 9000)
        );
    }

    #[test]
    fn invalid_values_fail_at_startup_naming_the_variable() {
        for (k, v) in [
            ("CONVERT_CONCURRENCY", "two"),
            ("CONVERT_TIMEOUT_SECONDS", "-1"),
            ("PORT", "70000"),
            ("CONVERT_ZIP_MAX_RATIO", "1.5"),
        ] {
            let e = cfg(&[(k, v)]).unwrap_err();
            assert!(e.0.contains(k), "{e}");
        }
    }
}
