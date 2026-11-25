//! Python-service configuration semantics (`pydantic-settings`, `case_sensitive=False`,
//! `env_file=None`, `extra="ignore"`).

use crate::{ConfigError, Env};

fn split_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    }
}

fn digits_only(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// pydantic v2 lax `str -> int`: trims whitespace; optional sign; ASCII digits with single `_`
/// separators BETWEEN digits; optionally a fraction made only of zeros (`12.0` is 12; `12.5`,
/// `12.` and `1e3` are not). Verified against the real parser over every string up to length 5
/// of `10_.e+-` (19,607 strings) plus explicit cases.
///
/// Two deliberate differences (pinned in `tests/matrices.rs`): pydantic accepts values beyond
/// `i64` (this returns `None`), and it accepts 60 malformed strings such as `0-1` (-1) and
/// `0__1` (1) because of how it strips leading zeros (this refuses them, so a typo fails
/// startup loudly instead of being read as a different number).
pub fn parse_int(s: &str) -> Option<i64> {
    let (neg, body) = split_sign(s.trim());
    let (int_part, fraction) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    if let Some(f) = fraction
        && (f.is_empty() || !f.bytes().all(|b| b == b'0'))
    {
        return None;
    }
    let b = int_part.as_bytes();
    if b.first().is_none_or(|c| !c.is_ascii_digit()) || b.last().is_none_or(|c| !c.is_ascii_digit())
    {
        return None;
    }
    if int_part.contains("__") || !int_part.bytes().all(|c| c.is_ascii_digit() || c == b'_') {
        return None;
    }
    let digits: String = int_part.chars().filter(|&c| c != '_').collect();
    let magnitude: i128 = digits.parse().ok()?;
    i64::try_from(if neg { -magnitude } else { magnitude }).ok()
}

/// A decimal float literal without sign: `digits [. digits] [e [+-] digits]` or
/// `. digits [e ...]`, at least one mantissa digit (so `1.`, `.5`, `1.e2` are fine; `.`, `e5`,
/// `1e` are not).
fn is_decimal_literal(s: &str) -> bool {
    let (mantissa, exponent) = match s.find(['e', 'E']) {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    let (int_part, frac) = match mantissa.split_once('.') {
        Some((i, f)) => (i, f),
        None => (mantissa, ""),
    };
    let all_digits = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(int_part) || !all_digits(frac) || (int_part.is_empty() && frac.is_empty()) {
        return false;
    }
    match exponent {
        None => true,
        Some(e) => digits_only(e.strip_prefix(['+', '-']).unwrap_or(e)),
    }
}

/// pydantic v2 lax `str -> float`: trims whitespace; refuses a leading, trailing or doubled `_`
/// anywhere (then ignores the rest, e.g. `1_.5`, `1e1_0`, `in_f`, `+_1` are all accepted by
/// pydantic); then a decimal literal, or `inf` / `infinity` / `nan` in any case with an optional
/// sign. No hex, no non-ASCII digits. Verified over the same 19,607-string enumeration.
pub fn parse_float(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() || t.starts_with('_') || t.ends_with('_') || t.contains("__") {
        return None;
    }
    let cleaned: String = t.chars().filter(|&c| c != '_').collect();
    let (neg, rest) = split_sign(&cleaned);
    match rest.to_ascii_lowercase().as_str() {
        "inf" | "infinity" => {
            return Some(if neg {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            });
        }
        "nan" => return Some(f64::NAN),
        _ => {}
    }
    if !is_decimal_literal(rest) {
        return None;
    }
    cleaned.parse::<f64>().ok()
}

/// pydantic v2 lax `str -> bool`: case-insensitive `1/true/t/yes/y/on` and `0/false/f/no/n/off`;
/// NO whitespace trimming.
pub fn parse_bool(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" => Some(true),
        "0" | "false" | "f" | "no" | "n" | "off" => Some(false),
        _ => None,
    }
}

/// Reads fields like a pydantic `Settings` class: a missing variable gives the default; a
/// variable that IS set (even to `""`) and cannot be parsed is a problem that fails startup.
pub struct Reader<'a> {
    env: &'a Env,
    problems: Vec<String>,
}

impl<'a> Reader<'a> {
    pub fn new(env: &'a Env) -> Self {
        Self {
            env,
            problems: Vec::new(),
        }
    }

    fn raw(&self, name: &str) -> Option<&str> {
        self.env.get_ci(name)
    }

    pub fn string(&self, name: &str, default: &str) -> String {
        self.raw(name).unwrap_or(default).to_owned()
    }

    fn typed<T>(
        &mut self,
        name: &str,
        default: T,
        kind: &str,
        parse: impl Fn(&str) -> Option<T>,
    ) -> T {
        match self.raw(name) {
            None => default,
            Some(v) => parse(v).unwrap_or_else(|| {
                self.problems
                    .push(format!("{} is not a valid {kind}", name.to_uppercase()));
                default
            }),
        }
    }

    pub fn int(&mut self, name: &str, default: i64) -> i64 {
        self.typed(name, default, "integer", parse_int)
    }

    pub fn float(&mut self, name: &str, default: f64) -> f64 {
        self.typed(name, default, "number", parse_float)
    }

    pub fn boolean(&mut self, name: &str, default: bool) -> bool {
        self.typed(name, default, "boolean", parse_bool)
    }

    /// Record a validation problem of your own (names only, never values).
    pub fn problem(&mut self, message: impl Into<String>) {
        self.problems.push(message.into());
    }

    /// Fail startup if any field was unparseable.
    pub fn finish(self) -> Result<(), ConfigError> {
        if self.problems.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::new("invalid configuration:", self.problems))
        }
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }
}

/// `TB_ENV` (stripped, lower-cased) is `production` or `prod`.
pub fn is_production(tb_env: &str) -> bool {
    matches!(tb_env.trim().to_lowercase().as_str(), "production" | "prod")
}

/// The Python `_enforce_prod_safety` outcome: nothing outside production; in production a fixed
/// header followed by one line per problem.
pub fn refuse_insecure_in_production(
    tb_env: &str,
    problems: Vec<String>,
) -> Result<(), ConfigError> {
    if !is_production(tb_env) || problems.is_empty() {
        return Ok(());
    }
    Err(ConfigError::new(
        "refusing to start in production with insecure configuration:",
        problems,
    ))
}
