//! Equivalence rules. Every relaxation carries a mandatory, non-empty `reason`.

use regex::Regex;
use regex::bytes::Regex as BytesRegex;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum RulesError {
    #[error("rules are not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("rule `{what}` has an empty `reason`; every relaxation must be justified")]
    MissingReason { what: String },
    #[error("rule `{what}` has an invalid pattern: {source}")]
    BadPattern { what: String, source: regex::Error },
    #[error("rule `{what}` has an invalid JSON path `{path}`: {why}")]
    BadPath {
        what: String,
        path: String,
        why: String,
    },
}

// ---- wire format -----------------------------------------------------------

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRules {
    #[serde(default)]
    status: RawStatus,
    #[serde(default)]
    headers: RawHeaders,
    #[serde(default)]
    body: RawBody,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStatus {
    /// Pinned, documented differences, e.g. legacy 415 vs Rust 400 for a malformed
    /// framing header the Rust HTTP stack rejects earlier.
    #[serde(default)]
    accepted_differences: Vec<RawAcceptedStatus>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAcceptedStatus {
    legacy: u16,
    rust: u16,
    reason: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHeaders {
    #[serde(default)]
    ignore: Vec<RawIgnoreHeader>,
    #[serde(default)]
    dynamic: Vec<RawDynamicHeader>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIgnoreHeader {
    name: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDynamicHeader {
    name: String,
    pattern: String,
    reason: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBody {
    #[serde(default)]
    mode: RawMode,
    #[serde(default)]
    json: RawJson,
    #[serde(default)]
    normalize: Vec<RawNormalize>,
}

#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum RawMode {
    /// Byte-for-byte (after any `normalize` rules).
    #[default]
    Exact,
    /// Parse both as JSON and compare structurally.
    Json,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawJson {
    /// Also require object keys to appear in the same order.
    #[serde(default)]
    ordered_keys: bool,
    #[serde(default)]
    ignore_paths: Vec<RawIgnorePath>,
    #[serde(default)]
    dynamic_paths: Vec<RawDynamicPath>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIgnorePath {
    path: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDynamicPath {
    path: String,
    pattern: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNormalize {
    pattern: String,
    replace: String,
    reason: String,
}

// ---- compiled rules --------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seg {
    Key(String),
    Idx(usize),
    Any,
}

#[derive(Debug, Clone)]
pub struct JsonPath {
    pub text: String,
    pub segs: Vec<Seg>,
}

impl JsonPath {
    /// Parse `$`, `.key`, `[0]`, `[*]`, `.*`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let rest = text.strip_prefix('$').ok_or("must start with `$`")?;
        let mut segs = Vec::new();
        let chars: Vec<char> = rest.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '.' => {
                    i += 1;
                    let start = i;
                    while i < chars.len() && chars[i] != '.' && chars[i] != '[' {
                        i += 1;
                    }
                    let key: String = chars[start..i].iter().collect();
                    if key.is_empty() {
                        return Err("empty key after `.`".into());
                    }
                    segs.push(if key == "*" { Seg::Any } else { Seg::Key(key) });
                }
                '[' => {
                    let close = chars[i..]
                        .iter()
                        .position(|c| *c == ']')
                        .ok_or("unclosed `[`")?
                        + i;
                    let inner: String = chars[i + 1..close].iter().collect();
                    segs.push(if inner == "*" {
                        Seg::Any
                    } else {
                        Seg::Idx(inner.parse().map_err(|_| format!("bad index `{inner}`"))?)
                    });
                    i = close + 1;
                }
                c => return Err(format!("unexpected `{c}`")),
            }
        }
        Ok(Self {
            text: text.to_owned(),
            segs,
        })
    }

    /// Does this pattern select the concrete location `loc`?
    pub fn matches(&self, loc: &[Seg]) -> bool {
        self.segs.len() == loc.len()
            && self.segs.iter().zip(loc).all(|(p, l)| match (p, l) {
                (Seg::Any, _) => true,
                (a, b) => a == b,
            })
    }
}

#[derive(Debug, Clone)]
pub struct AcceptedStatus {
    pub legacy: u16,
    pub rust: u16,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct IgnoreHeader {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct DynamicHeader {
    pub name: String,
    pub pattern: Regex,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct IgnorePath {
    pub path: JsonPath,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct DynamicPath {
    pub path: JsonPath,
    pub pattern: Regex,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct Normalize {
    pub pattern: BytesRegex,
    pub pattern_text: String,
    pub replace: Vec<u8>,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyMode {
    Exact,
    Json,
}

/// Validated, compiled equivalence rules.
#[derive(Debug, Clone)]
pub struct Rules {
    pub accepted_status: Vec<AcceptedStatus>,
    pub ignore_headers: Vec<IgnoreHeader>,
    pub dynamic_headers: Vec<DynamicHeader>,
    pub body_mode: BodyMode,
    pub ordered_keys: bool,
    pub ignore_paths: Vec<IgnorePath>,
    pub dynamic_paths: Vec<DynamicPath>,
    pub normalize: Vec<Normalize>,
}

impl Default for Rules {
    /// The strictest rules: status, every header and every body byte must match.
    fn default() -> Self {
        Self {
            accepted_status: vec![],
            ignore_headers: vec![],
            dynamic_headers: vec![],
            body_mode: BodyMode::Exact,
            ordered_keys: false,
            ignore_paths: vec![],
            dynamic_paths: vec![],
            normalize: vec![],
        }
    }
}

fn need_reason(what: &str, reason: &str) -> Result<(), RulesError> {
    if reason.trim().is_empty() {
        return Err(RulesError::MissingReason {
            what: what.to_owned(),
        });
    }
    Ok(())
}

fn compile(what: &str, pattern: &str) -> Result<Regex, RulesError> {
    Regex::new(pattern).map_err(|source| RulesError::BadPattern {
        what: what.to_owned(),
        source,
    })
}

fn path(what: &str, text: &str) -> Result<JsonPath, RulesError> {
    JsonPath::parse(text).map_err(|why| RulesError::BadPath {
        what: what.to_owned(),
        path: text.to_owned(),
        why,
    })
}

impl Rules {
    /// Parse and validate rules from JSON.
    pub fn from_json(text: &str) -> Result<Self, RulesError> {
        let raw: RawRules = serde_json::from_str(text)?;
        let mut rules = Rules::default();

        for a in raw.status.accepted_differences {
            need_reason(&format!("status {}->{}", a.legacy, a.rust), &a.reason)?;
            rules.accepted_status.push(AcceptedStatus {
                legacy: a.legacy,
                rust: a.rust,
                reason: a.reason,
            });
        }
        for h in raw.headers.ignore {
            need_reason(&format!("ignore header {}", h.name), &h.reason)?;
            rules.ignore_headers.push(IgnoreHeader {
                name: h.name.to_ascii_lowercase(),
                reason: h.reason,
            });
        }
        for h in raw.headers.dynamic {
            let what = format!("dynamic header {}", h.name);
            need_reason(&what, &h.reason)?;
            rules.dynamic_headers.push(DynamicHeader {
                pattern: compile(&what, &h.pattern)?,
                name: h.name.to_ascii_lowercase(),
                reason: h.reason,
            });
        }
        rules.body_mode = match raw.body.mode {
            RawMode::Exact => BodyMode::Exact,
            RawMode::Json => BodyMode::Json,
        };
        rules.ordered_keys = raw.body.json.ordered_keys;
        for p in raw.body.json.ignore_paths {
            let what = format!("ignore path {}", p.path);
            need_reason(&what, &p.reason)?;
            rules.ignore_paths.push(IgnorePath {
                path: path(&what, &p.path)?,
                reason: p.reason,
            });
        }
        for p in raw.body.json.dynamic_paths {
            let what = format!("dynamic path {}", p.path);
            need_reason(&what, &p.reason)?;
            rules.dynamic_paths.push(DynamicPath {
                path: path(&what, &p.path)?,
                pattern: compile(&what, &p.pattern)?,
                reason: p.reason,
            });
        }
        for n in raw.body.normalize {
            let what = format!("normalize /{}/", n.pattern);
            need_reason(&what, &n.reason)?;
            rules.normalize.push(Normalize {
                pattern: BytesRegex::new(&n.pattern).map_err(|source| RulesError::BadPattern {
                    what: what.clone(),
                    source,
                })?,
                pattern_text: n.pattern,
                replace: n.replace.into_bytes(),
                reason: n.reason,
            });
        }
        Ok(rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_rules_are_the_strictest() {
        let r = Rules::from_json("{}").unwrap();
        assert!(r.ignore_headers.is_empty() && r.normalize.is_empty());
        assert_eq!(r.body_mode, BodyMode::Exact);
    }

    #[test]
    fn a_relaxation_without_a_reason_is_rejected() {
        let e = Rules::from_json(r#"{"headers":{"ignore":[{"name":"date","reason":"  "}]}}"#)
            .unwrap_err();
        assert!(matches!(e, RulesError::MissingReason { .. }), "{e}");
        assert!(
            Rules::from_json(
                r#"{"body":{"normalize":[{"pattern":"x","replace":"","reason":""}]}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn unknown_fields_are_rejected_so_typos_cannot_loosen_nothing_silently() {
        assert!(Rules::from_json(r#"{"headres":{}}"#).is_err());
    }

    #[test]
    fn bad_regex_and_bad_path_are_rejected() {
        assert!(
            Rules::from_json(
                r#"{"headers":{"dynamic":[{"name":"a","pattern":"(","reason":"r"}]}}"#
            )
            .is_err()
        );
        assert!(
            Rules::from_json(r#"{"body":{"json":{"ignore_paths":[{"path":"a.b","reason":"r"}]}}}"#)
                .is_err()
        );
    }

    #[test]
    fn json_path_parsing_and_matching() {
        let p = JsonPath::parse("$.sheets[*].name").unwrap();
        let loc = [
            Seg::Key("sheets".into()),
            Seg::Idx(3),
            Seg::Key("name".into()),
        ];
        assert!(p.matches(&loc));
        assert!(!p.matches(&loc[..2]));
        let q = JsonPath::parse("$.a[1]").unwrap();
        assert!(q.matches(&[Seg::Key("a".into()), Seg::Idx(1)]));
        assert!(!q.matches(&[Seg::Key("a".into()), Seg::Idx(2)]));
        assert!(JsonPath::parse("$").unwrap().matches(&[]));
        assert!(JsonPath::parse("$.").is_err());
        assert!(JsonPath::parse("$[x]").is_err());
    }
}
