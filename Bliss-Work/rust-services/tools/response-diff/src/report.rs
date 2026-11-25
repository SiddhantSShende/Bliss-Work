//! The result of a comparison: machine-readable (for CI) and human-readable.

use std::fmt::Write as _;

use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// Identical under the configured rules.
    Pass,
    /// Identical except for differences that are pinned and justified in the rules.
    PassWithAcceptedDifferences,
    Fail,
}

/// One concrete difference. `legacy` is the reference (Go/Python) side.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mismatch {
    Status {
        legacy: u16,
        rust: u16,
    },
    HeaderMissingInRust {
        name: String,
        legacy: Vec<String>,
    },
    HeaderExtraInRust {
        name: String,
        rust: Vec<String>,
    },
    HeaderValue {
        name: String,
        legacy: Vec<String>,
        rust: Vec<String>,
    },
    DynamicHeader {
        name: String,
        side: Side,
        values: Vec<String>,
        pattern: String,
    },
    BodyBytes {
        first_diff_offset: u64,
        legacy_len: u64,
        rust_len: u64,
        legacy_context_hex: String,
        rust_context_hex: String,
    },
    BodyDigestOnly {
        legacy_sha256: String,
        rust_sha256: String,
        note: String,
    },
    BodyNotInline {
        side: Side,
        note: String,
    },
    JsonParse {
        side: Side,
        error: String,
    },
    JsonValue {
        path: String,
        legacy: Value,
        rust: Value,
    },
    JsonMissingInRust {
        path: String,
        legacy: Value,
    },
    JsonExtraInRust {
        path: String,
        rust: Value,
    },
    JsonArrayLen {
        path: String,
        legacy: usize,
        rust: usize,
    },
    JsonKeyOrder {
        path: String,
        legacy: Vec<String>,
        rust: Vec<String>,
    },
    DynamicPath {
        path: String,
        side: Side,
        value: Value,
        pattern: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Legacy,
    Rust,
}

/// A relaxation that actually fired during this comparison, with its justification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AppliedRule {
    pub rule: String,
    pub target: String,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiffReport {
    pub scenario: String,
    pub verdict: Verdict,
    pub mismatches: Vec<Mismatch>,
    pub applied: Vec<AppliedRule>,
}

impl DiffReport {
    pub fn passed(&self) -> bool {
        self.verdict != Verdict::Fail
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
    }

    /// Human-readable report: verdict, every mismatch, every relaxation that fired.
    pub fn render_text(&self) -> String {
        let mut o = String::new();
        let tag = match self.verdict {
            Verdict::Pass => "PASS",
            Verdict::PassWithAcceptedDifferences => "PASS (accepted differences)",
            Verdict::Fail => "FAIL",
        };
        let _ = writeln!(o, "[{tag}] {}", self.scenario);
        for m in &self.mismatches {
            let _ = writeln!(o, "  - {}", describe(m));
        }
        for a in &self.applied {
            let _ = writeln!(o, "  ~ {} on {}: {}", a.rule, a.target, a.reason);
        }
        o
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 160 {
        format!("{}…", s.chars().take(160).collect::<String>())
    } else {
        s
    }
}

fn describe(m: &Mismatch) -> String {
    match m {
        Mismatch::Status { legacy, rust } => format!("status: legacy {legacy} != rust {rust}"),
        Mismatch::HeaderMissingInRust { name, legacy } => {
            format!("header `{name}` present in legacy {legacy:?} but absent in rust")
        }
        Mismatch::HeaderExtraInRust { name, rust } => {
            format!("header `{name}` present in rust {rust:?} but absent in legacy")
        }
        Mismatch::HeaderValue { name, legacy, rust } => {
            format!("header `{name}`: legacy {legacy:?} != rust {rust:?}")
        }
        Mismatch::DynamicHeader {
            name,
            side,
            values,
            pattern,
        } => {
            format!(
                "dynamic header `{name}` on {side:?} side {values:?} does not match /{pattern}/"
            )
        }
        Mismatch::BodyBytes {
            first_diff_offset,
            legacy_len,
            rust_len,
            legacy_context_hex,
            rust_context_hex,
        } => format!(
            "body differs at byte {first_diff_offset} (legacy {legacy_len} B, rust {rust_len} B)\n      legacy: {legacy_context_hex}\n      rust:   {rust_context_hex}"
        ),
        Mismatch::BodyDigestOnly {
            legacy_sha256,
            rust_sha256,
            note,
        } => {
            format!("body digests differ ({note}): legacy {legacy_sha256} != rust {rust_sha256}")
        }
        Mismatch::BodyNotInline { side, note } => {
            format!("{side:?} body not stored inline: {note}")
        }
        Mismatch::JsonParse { side, error } => format!("{side:?} body is not valid JSON: {error}"),
        Mismatch::JsonValue { path, legacy, rust } => {
            format!(
                "json {path}: legacy {} != rust {}",
                short(legacy),
                short(rust)
            )
        }
        Mismatch::JsonMissingInRust { path, legacy } => {
            format!(
                "json {path}: present in legacy ({}) but missing in rust",
                short(legacy)
            )
        }
        Mismatch::JsonExtraInRust { path, rust } => {
            format!(
                "json {path}: present in rust ({}) but missing in legacy",
                short(rust)
            )
        }
        Mismatch::JsonArrayLen { path, legacy, rust } => {
            format!("json {path}: array length legacy {legacy} != rust {rust}")
        }
        Mismatch::JsonKeyOrder { path, legacy, rust } => {
            format!("json {path}: key order legacy {legacy:?} != rust {rust:?}")
        }
        Mismatch::DynamicPath {
            path,
            side,
            value,
            pattern,
        } => {
            format!(
                "json {path}: {side:?} value {} does not match /{pattern}/",
                short(value)
            )
        }
    }
}
