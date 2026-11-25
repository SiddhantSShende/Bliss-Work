//! Go-service configuration semantics (`getEnv`, `getInt`, `getDuration`, `== "true"`).

use std::time::Duration;

use crate::Env;

/// Go's `strconv.Atoi`: an optional `+`/`-`, then ASCII digits only; no whitespace, no `_`, no
/// prefix; must fit in an `int` (64-bit).
pub fn atoi(s: &str) -> Option<i64> {
    let (neg, digits) = match s.as_bytes().first()? {
        b'+' => (false, &s[1..]),
        b'-' => (true, &s[1..]),
        _ => (false, s),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Accumulate negatively so i64::MIN is representable, like ParseInt.
    let mut acc: i64 = 0;
    for b in digits.bytes() {
        acc = acc.checked_mul(10)?.checked_sub(i64::from(b - b'0'))?;
    }
    if neg { Some(acc) } else { acc.checked_neg() }
}

/// Go's `strings.ToUpper`: each rune is mapped on its own with the simple (one-to-one) case
/// mapping, so `ß` stays `ß`. (Rust's `str::to_uppercase` applies the full mapping and turns it
/// into `SS`; the real legacy binary was run to confirm Go does not.)
pub fn to_upper(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut up = c.to_uppercase();
            match (up.next(), up.next()) {
                (Some(single), None) => single,
                _ => c,
            }
        })
        .collect()
}

/// Go's `strings.TrimSpace`.
pub fn trim_space(s: &str) -> &str {
    s.trim()
}

/// The largest whole-second count whose nanosecond value still fits Go's `int64` Duration.
pub const MAX_GO_SECONDS: i64 = i64::MAX / 1_000_000_000;

/// Go's `time.Duration.String()`: `0s`, `1.5ms`, `5s`, `1m0s`, `1h0m0s`, `27777h46m39s`.
pub fn format_duration(d: Duration) -> String {
    let nanos = d.as_nanos();
    if nanos == 0 {
        return "0s".to_owned();
    }
    let trim_frac = |whole: u128, frac: u128, width: usize| -> String {
        if frac == 0 {
            return whole.to_string();
        }
        let f = format!("{frac:0width$}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    };
    if nanos < 1_000 {
        return format!("{nanos}ns");
    }
    if nanos < 1_000_000 {
        return format!("{}\u{b5}s", trim_frac(nanos / 1_000, nanos % 1_000, 3));
    }
    if nanos < 1_000_000_000 {
        return format!("{}ms", trim_frac(nanos / 1_000_000, nanos % 1_000_000, 6));
    }
    let secs_total = nanos / 1_000_000_000;
    let sub = nanos % 1_000_000_000;
    let (hours, minutes, secs) = (secs_total / 3600, (secs_total / 60) % 60, secs_total % 60);
    let s = format!("{}s", trim_frac(secs, sub, 9));
    if hours > 0 {
        format!("{hours}h{minutes}m{s}")
    } else if minutes > 0 {
        format!("{minutes}m{s}")
    } else {
        s
    }
}

/// Reads variables the way the Go services' `config.Load` does. Never fails; the names of
/// variables whose value was set but unusable are collected so the caller can LOG them (the
/// legacy code ignored them silently; the behaviour is unchanged, the visibility is new).
pub struct Lenient<'a> {
    env: &'a Env,
    ignored: Vec<String>,
}

impl<'a> Lenient<'a> {
    pub fn new(env: &'a Env) -> Self {
        Self {
            env,
            ignored: Vec::new(),
        }
    }

    /// `getEnv`: unset or empty gives the default.
    pub fn string(&self, key: &str, default: &str) -> String {
        match self.env.get(key) {
            Some(v) if !v.is_empty() => v.to_owned(),
            _ => default.to_owned(),
        }
    }

    /// `getInt`: a value that parses and is `> 0`; otherwise the default.
    pub fn positive_int(&mut self, key: &str, default: i64) -> i64 {
        match self.env.get(key) {
            None | Some("") => default,
            Some(v) => match atoi(v) {
                Some(n) if n > 0 => n,
                _ => {
                    self.ignored.push(key.to_owned());
                    default
                }
            },
        }
    }

    /// `getDuration`: whole seconds, `> 0`; otherwise the default.
    ///
    /// Difference from Go, on purpose: Go multiplies by `time.Second` in an `int64` of
    /// nanoseconds, so a value above 9,223,372,036 silently WRAPS to a nonsense (possibly
    /// negative) `Duration` (a `time.NewTicker` panic for the sweep interval). Such a value is
    /// treated like any other unusable one here: ignored, default used.
    pub fn seconds(&mut self, key: &str, default: Duration) -> Duration {
        match self.positive_int(key, -1) {
            n if n > 0 && n <= MAX_GO_SECONDS => Duration::from_secs(n.unsigned_abs()),
            n => {
                if n > MAX_GO_SECONDS {
                    self.ignored.push(key.to_owned());
                }
                default
            }
        }
    }

    /// `getEnv(key, "false") == "true"`: exactly the lowercase string `true`.
    pub fn flag_true(&self, key: &str) -> bool {
        self.env.get(key) == Some("true")
    }

    /// Variables that were set to something unusable and fell back to their default.
    pub fn ignored(&self) -> &[String] {
        &self.ignored
    }
}

/// `slog.Level.UnmarshalText`: `DEBUG|INFO|WARN|ERROR` (case-insensitive) with an optional
/// `+N`/`-N` offset, as the numeric level (DEBUG -4, INFO 0, WARN 4, ERROR 8). `None` for
/// anything else (the Go callers then use INFO).
pub fn slog_level(s: &str) -> Option<i32> {
    let (name, offset) = match s.find(['+', '-']) {
        Some(i) => (&s[..i], Some(&s[i..])),
        None => (s, None),
    };
    let base = match name.to_ascii_uppercase().as_str() {
        "DEBUG" => -4,
        "INFO" => 0,
        "WARN" => 4,
        "ERROR" => 8,
        _ => return None,
    };
    match offset {
        None => Some(base),
        Some(o) => Some(base + i32::try_from(atoi(o)?).ok()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atoi_accepts_exactly_what_go_accepts() {
        for (s, want) in [
            ("5", Some(5)),
            ("+5", Some(5)),
            ("-5", Some(-5)),
            ("007", Some(7)),
            ("0", Some(0)),
            ("-0", Some(0)),
            ("9223372036854775807", Some(i64::MAX)),
            ("-9223372036854775808", Some(i64::MIN)),
        ] {
            assert_eq!(atoi(s), want, "{s}");
        }
        for s in [
            "",
            "+",
            "-",
            " 5",
            "5 ",
            "1.5",
            "5_0",
            "0x10",
            "1e3",
            "\u{663}",
            "12abc",
            "9223372036854775808",
            "-9223372036854775809",
            "++5",
        ] {
            assert_eq!(atoi(s), None, "{s:?}");
        }
    }

    #[test]
    fn to_upper_is_simple_case_mapping() {
        assert_eq!(to_upper("plaintext"), "PLAINTEXT");
        assert_eq!(to_upper("\u{df}"), "\u{df}"); // ß is NOT SS
        assert_eq!(to_upper("\u{fc}n\u{ef}"), "\u{dc}N\u{cf}");
        assert_eq!(to_upper("\u{149}"), "\u{149}"); // no simple uppercase
        assert_eq!(to_upper("\u{1c6}"), "\u{1c4}"); // dz-caron has one
        assert_eq!(to_upper("scram-sha-256"), "SCRAM-SHA-256");
    }

    #[test]
    fn durations_print_like_go() {
        for (d, want) in [
            (Duration::ZERO, "0s"),
            (Duration::from_nanos(1), "1ns"),
            (Duration::from_nanos(1500), "1.5\u{b5}s"),
            (Duration::from_millis(1), "1ms"),
            (Duration::from_micros(1500), "1.5ms"),
            (Duration::from_millis(50), "50ms"),
            (Duration::from_secs(1), "1s"),
            (Duration::from_millis(1500), "1.5s"),
            (Duration::from_secs(60), "1m0s"),
            (Duration::from_secs(300), "5m0s"),
            (Duration::from_secs(3600), "1h0m0s"),
            (Duration::from_secs(3661), "1h1m1s"),
            (Duration::from_secs(99_999_999), "27777h46m39s"),
            (Duration::from_secs(9_223_372_036), "2562047h47m16s"),
        ] {
            assert_eq!(format_duration(d), want, "{d:?}");
        }
    }

    #[test]
    fn seconds_above_go_overflow_fall_back_to_default() {
        let env = Env::from_pairs([("A", "9223372036"), ("B", "9223372037"), ("C", "5")]);
        let mut l = Lenient::new(&env);
        let dflt = Duration::from_secs(60);
        assert_eq!(l.seconds("A", dflt), Duration::from_secs(9_223_372_036));
        assert_eq!(l.seconds("B", dflt), dflt);
        assert_eq!(l.seconds("C", dflt), Duration::from_secs(5));
        assert_eq!(l.ignored(), ["B"]);
    }

    #[test]
    fn slog_levels_follow_the_text_grammar() {
        for (s, want) in [
            ("debug", Some(-4)),
            ("DEBUG", Some(-4)),
            ("Info", Some(0)),
            ("WARN", Some(4)),
            ("error", Some(8)),
            ("INFO+2", Some(2)),
            ("info-1", Some(-1)),
            ("DEBUG-4", Some(-8)),
        ] {
            assert_eq!(slog_level(s), want, "{s}");
        }
        for s in [
            "", "warning", "trace", "bogus", " info", "info+", "info+x", "+2",
        ] {
            assert_eq!(slog_level(s), None, "{s:?}");
        }
    }
}
