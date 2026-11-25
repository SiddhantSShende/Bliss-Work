//! The comparison algorithm: status, then headers, then body.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::model::{Exchange, RecordedResponse};
use crate::report::{AppliedRule, DiffReport, Mismatch, Side, Verdict};
use crate::rules::{BodyMode, Rules, Seg};

/// Compare the legacy (reference) exchange against the Rust one.
///
/// Requests are not compared: the two exchanges are expected to come from the same
/// scenario. Only the observable response is judged.
pub fn compare(legacy: &Exchange, rust: &Exchange, rules: &Rules) -> DiffReport {
    let mut ctx = Ctx {
        mismatches: vec![],
        applied: vec![],
    };
    let (l, r) = (&legacy.response, &rust.response);

    if l.status != r.status {
        if let Some(a) = rules
            .accepted_status
            .iter()
            .find(|a| a.legacy == l.status && a.rust == r.status)
        {
            ctx.applied.push(AppliedRule {
                rule: "accepted_status_difference".into(),
                target: format!("{} -> {}", l.status, r.status),
                reason: a.reason.clone(),
            });
            // The two sides failed differently on purpose; their headers and bodies
            // are not comparable, so the comparison stops here, visibly.
            return finish(legacy, ctx, true);
        }
        ctx.mismatches.push(Mismatch::Status {
            legacy: l.status,
            rust: r.status,
        });
    }

    compare_headers(l, r, rules, &mut ctx);
    compare_body(l, r, rules, &mut ctx);
    finish(legacy, ctx, false)
}

struct Ctx {
    mismatches: Vec<Mismatch>,
    applied: Vec<AppliedRule>,
}

impl Ctx {
    fn applied_once(&mut self, rule: &str, target: &str, reason: &str) {
        let entry = AppliedRule {
            rule: rule.into(),
            target: target.into(),
            reason: reason.into(),
        };
        if !self.applied.contains(&entry) {
            self.applied.push(entry);
        }
    }
}

fn finish(legacy: &Exchange, ctx: Ctx, accepted: bool) -> DiffReport {
    let verdict = if !ctx.mismatches.is_empty() {
        Verdict::Fail
    } else if accepted {
        Verdict::PassWithAcceptedDifferences
    } else {
        Verdict::Pass
    };
    DiffReport {
        scenario: legacy.scenario.clone(),
        verdict,
        mismatches: ctx.mismatches,
        applied: ctx.applied,
    }
}

// ---- headers ---------------------------------------------------------------

fn header_map(r: &RecordedResponse) -> BTreeMap<String, Vec<String>> {
    let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for h in &r.headers {
        m.entry(h.name.clone()).or_default().push(h.value.clone());
    }
    m
}

fn compare_headers(l: &RecordedResponse, r: &RecordedResponse, rules: &Rules, ctx: &mut Ctx) {
    let mut lm = header_map(l);
    let mut rm = header_map(r);

    for ig in &rules.ignore_headers {
        if lm.remove(&ig.name).is_some() | rm.remove(&ig.name).is_some() {
            ctx.applied_once("ignore_header", &ig.name, &ig.reason);
        }
    }
    for dy in &rules.dynamic_headers {
        let (lv, rv) = (lm.remove(&dy.name), rm.remove(&dy.name));
        if lv.is_none() && rv.is_none() {
            continue;
        }
        ctx.applied_once("dynamic_header", &dy.name, &dy.reason);
        for (side, vals) in [(Side::Legacy, lv), (Side::Rust, rv)] {
            match vals {
                // A dynamic header must still EXIST on both sides.
                None => ctx.mismatches.push(Mismatch::DynamicHeader {
                    name: dy.name.clone(),
                    side,
                    values: vec![],
                    pattern: dy.pattern.as_str().to_owned(),
                }),
                Some(vals) => {
                    if !vals.iter().all(|v| dy.pattern.is_match(v)) {
                        ctx.mismatches.push(Mismatch::DynamicHeader {
                            name: dy.name.clone(),
                            side,
                            values: vals,
                            pattern: dy.pattern.as_str().to_owned(),
                        });
                    }
                }
            }
        }
    }

    let names: std::collections::BTreeSet<&String> = lm.keys().chain(rm.keys()).collect();
    for name in names {
        match (lm.get(name), rm.get(name)) {
            (Some(lv), Some(rv)) if lv == rv => {}
            (Some(lv), Some(rv)) => ctx.mismatches.push(Mismatch::HeaderValue {
                name: name.clone(),
                legacy: lv.clone(),
                rust: rv.clone(),
            }),
            (Some(lv), None) => {
                ctx.mismatches.push(Mismatch::HeaderMissingInRust {
                    name: name.clone(),
                    legacy: lv.clone(),
                });
            }
            (None, Some(rv)) => {
                ctx.mismatches.push(Mismatch::HeaderExtraInRust {
                    name: name.clone(),
                    rust: rv.clone(),
                });
            }
            (None, None) => {}
        }
    }
}

// ---- body ------------------------------------------------------------------

fn compare_body(l: &RecordedResponse, r: &RecordedResponse, rules: &Rules, ctx: &mut Ctx) {
    let (lb, rb) = match (l.body.bytes(), r.body.bytes()) {
        (Ok(Some(lb)), Ok(Some(rb))) => (lb, rb),
        (Ok(None), _) | (_, Ok(None)) | (Err(_), _) | (_, Err(_)) => {
            // At least one side was too large to store inline.
            if !rules.normalize.is_empty() || rules.body_mode == BodyMode::Json {
                for (side, b) in [(Side::Legacy, &l.body), (Side::Rust, &r.body)] {
                    if b.b64.is_none() {
                        ctx.mismatches.push(Mismatch::BodyNotInline {
                            side,
                            note: "normalization / JSON comparison needs the bytes".into(),
                        });
                    }
                }
            } else if l.body.sha256 != r.body.sha256 || l.body.len != r.body.len {
                ctx.mismatches.push(Mismatch::BodyDigestOnly {
                    legacy_sha256: l.body.sha256.clone(),
                    rust_sha256: r.body.sha256.clone(),
                    note: "body too large to store inline".into(),
                });
            }
            return;
        }
    };

    let (lb, rb) = (normalize(lb, rules, ctx), normalize(rb, rules, ctx));
    match rules.body_mode {
        BodyMode::Exact => {
            if lb != rb {
                ctx.mismatches.push(first_difference(&lb, &rb));
            }
        }
        BodyMode::Json => compare_json_bodies(&lb, &rb, rules, ctx),
    }
}

fn normalize(mut bytes: Vec<u8>, rules: &Rules, ctx: &mut Ctx) -> Vec<u8> {
    for n in &rules.normalize {
        if n.pattern.is_match(&bytes) {
            ctx.applied_once(
                "normalize_body",
                &format!("/{}/", n.pattern_text),
                &n.reason,
            );
            bytes = n
                .pattern
                .replace_all(&bytes, n.replace.as_slice())
                .into_owned();
        }
    }
    bytes
}

fn hex_window(bytes: &[u8], at: usize) -> String {
    let start = at.saturating_sub(8);
    let end = (at + 24).min(bytes.len());
    bytes[start..end]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn first_difference(l: &[u8], r: &[u8]) -> Mismatch {
    let at = l
        .iter()
        .zip(r)
        .position(|(a, b)| a != b)
        .unwrap_or(l.len().min(r.len()));
    Mismatch::BodyBytes {
        first_diff_offset: at as u64,
        legacy_len: l.len() as u64,
        rust_len: r.len() as u64,
        legacy_context_hex: hex_window(l, at),
        rust_context_hex: hex_window(r, at),
    }
}

// ---- JSON ------------------------------------------------------------------

fn render_path(loc: &[Seg]) -> String {
    let mut s = String::from("$");
    for seg in loc {
        match seg {
            Seg::Key(k) => {
                s.push('.');
                s.push_str(k);
            }
            Seg::Idx(i) => s.push_str(&format!("[{i}]")),
            Seg::Any => s.push_str(".*"),
        }
    }
    s
}

fn compare_json_bodies(lb: &[u8], rb: &[u8], rules: &Rules, ctx: &mut Ctx) {
    let parse = |side, b: &[u8], ctx: &mut Ctx| match serde_json::from_slice::<Value>(b) {
        Ok(v) => Some(v),
        Err(e) => {
            ctx.mismatches.push(Mismatch::JsonParse {
                side,
                error: e.to_string(),
            });
            None
        }
    };
    let (lv, rv) = (parse(Side::Legacy, lb, ctx), parse(Side::Rust, rb, ctx));
    if let (Some(lv), Some(rv)) = (lv, rv) {
        walk(&lv, &rv, &mut Vec::new(), rules, ctx);
    }
}

/// Returns true if this location was handled by an ignore/dynamic rule.
fn rule_for(
    loc: &[Seg],
    l: Option<&Value>,
    r: Option<&Value>,
    rules: &Rules,
    ctx: &mut Ctx,
) -> bool {
    if let Some(ig) = rules.ignore_paths.iter().find(|i| i.path.matches(loc)) {
        ctx.applied_once("ignore_path", &ig.path.text, &ig.reason);
        return true;
    }
    if let Some(dy) = rules.dynamic_paths.iter().find(|d| d.path.matches(loc)) {
        ctx.applied_once("dynamic_path", &dy.path.text, &dy.reason);
        for (side, v) in [(Side::Legacy, l), (Side::Rust, r)] {
            let ok = v.is_some_and(|v| {
                let text = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                dy.pattern.is_match(&text)
            });
            if !ok {
                ctx.mismatches.push(Mismatch::DynamicPath {
                    path: render_path(loc),
                    side,
                    value: v.cloned().unwrap_or(Value::Null),
                    pattern: dy.pattern.as_str().to_owned(),
                });
            }
        }
        return true;
    }
    false
}

/// Keys of `o` in document order, minus any covered by an ignore rule.
fn visible_keys(
    o: &serde_json::Map<String, Value>,
    loc: &mut Vec<Seg>,
    rules: &Rules,
) -> Vec<String> {
    let mut out = Vec::new();
    for k in o.keys() {
        loc.push(Seg::Key(k.clone()));
        let ignored = rules.ignore_paths.iter().any(|i| i.path.matches(loc));
        loc.pop();
        if !ignored {
            out.push(k.clone());
        }
    }
    out
}

fn walk(l: &Value, r: &Value, loc: &mut Vec<Seg>, rules: &Rules, ctx: &mut Ctx) {
    if rule_for(loc, Some(l), Some(r), rules, ctx) {
        return;
    }
    match (l, r) {
        (Value::Object(lo), Value::Object(ro)) => {
            if rules.ordered_keys {
                let (lk, rk) = (visible_keys(lo, loc, rules), visible_keys(ro, loc, rules));
                // Same key set in a different order. (A differing key SET is reported
                // below as missing/extra keys, not as an ordering problem.)
                let mut same_set = (lk.clone(), rk.clone());
                same_set.0.sort();
                same_set.1.sort();
                if lk != rk && same_set.0 == same_set.1 {
                    ctx.mismatches.push(Mismatch::JsonKeyOrder {
                        path: render_path(loc),
                        legacy: lk,
                        rust: rk,
                    });
                }
            }
            for (k, lv) in lo {
                loc.push(Seg::Key(k.clone()));
                match ro.get(k) {
                    Some(rv) => walk(lv, rv, loc, rules, ctx),
                    None => {
                        if !rule_for(loc, Some(lv), None, rules, ctx) {
                            ctx.mismatches.push(Mismatch::JsonMissingInRust {
                                path: render_path(loc),
                                legacy: lv.clone(),
                            });
                        }
                    }
                }
                loc.pop();
            }
            for (k, rv) in ro {
                if !lo.contains_key(k) {
                    loc.push(Seg::Key(k.clone()));
                    if !rule_for(loc, None, Some(rv), rules, ctx) {
                        ctx.mismatches.push(Mismatch::JsonExtraInRust {
                            path: render_path(loc),
                            rust: rv.clone(),
                        });
                    }
                    loc.pop();
                }
            }
        }
        (Value::Array(la), Value::Array(ra)) => {
            if la.len() != ra.len() {
                ctx.mismatches.push(Mismatch::JsonArrayLen {
                    path: render_path(loc),
                    legacy: la.len(),
                    rust: ra.len(),
                });
            }
            for (i, (lv, rv)) in la.iter().zip(ra).enumerate() {
                loc.push(Seg::Idx(i));
                walk(lv, rv, loc, rules, ctx);
                loc.pop();
            }
        }
        // serde_json distinguishes integer and float numbers, so `1` != `1.0`:
        // serialization differences are exactly what this tool must surface.
        (l, r) if l == r => {}
        (l, r) => ctx.mismatches.push(Mismatch::JsonValue {
            path: render_path(loc),
            legacy: l.clone(),
            rust: r.clone(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Body, Header, RecordedRequest};

    fn ex(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Exchange {
        Exchange {
            scenario: "s".into(),
            implementation: "t".into(),
            redactions: vec![],
            request: RecordedRequest {
                method: "GET".into(),
                target: "/".into(),
                headers: vec![],
                body: Body::from_bytes(b""),
            },
            response: RecordedResponse {
                status,
                reason: String::new(),
                headers: headers.iter().map(|(n, v)| Header::new(n, v)).collect(),
                body: Body::from_bytes(body),
            },
        }
    }

    fn rules(json: &str) -> Rules {
        Rules::from_json(json).unwrap()
    }

    #[test]
    fn identical_exchanges_pass_under_the_strictest_rules() {
        let a = ex(200, &[("content-type", "text/plain")], b"ok");
        let rep = compare(&a, &a.clone(), &Rules::default());
        assert_eq!(rep.verdict, Verdict::Pass);
        assert!(rep.applied.is_empty());
    }

    #[test]
    fn status_difference_fails() {
        let rep = compare(&ex(200, &[], b""), &ex(500, &[], b""), &Rules::default());
        assert_eq!(rep.verdict, Verdict::Fail);
        assert_eq!(
            rep.mismatches[0],
            Mismatch::Status {
                legacy: 200,
                rust: 500
            }
        );
    }

    #[test]
    fn pinned_status_difference_passes_visibly_and_stops_comparing() {
        let r = rules(
            r#"{"status":{"accepted_differences":[{"legacy":415,"rust":400,"reason":"hyper rejects bad framing first"}]}}"#,
        );
        let rep = compare(
            &ex(415, &[("a", "1")], b"x"),
            &ex(400, &[("b", "2")], b"y"),
            &r,
        );
        assert_eq!(rep.verdict, Verdict::PassWithAcceptedDifferences);
        assert_eq!(rep.applied.len(), 1);
        // The same pair without the pin must fail.
        assert_eq!(
            compare(&ex(415, &[], b""), &ex(400, &[], b""), &Rules::default()).verdict,
            Verdict::Fail
        );
    }

    #[test]
    fn header_missing_extra_and_changed_are_reported() {
        let l = ex(200, &[("x-a", "1"), ("x-b", "2"), ("x-c", "3")], b"");
        let r = ex(200, &[("x-a", "1"), ("x-b", "9"), ("x-d", "4")], b"");
        let rep = compare(&l, &r, &Rules::default());
        assert!(rep.mismatches.contains(&Mismatch::HeaderValue {
            name: "x-b".into(),
            legacy: vec!["2".into()],
            rust: vec!["9".into()]
        }));
        assert!(rep.mismatches.contains(&Mismatch::HeaderMissingInRust {
            name: "x-c".into(),
            legacy: vec!["3".into()]
        }));
        assert!(rep.mismatches.contains(&Mismatch::HeaderExtraInRust {
            name: "x-d".into(),
            rust: vec!["4".into()]
        }));
    }

    #[test]
    fn repeated_header_order_is_significant() {
        let l = ex(200, &[("set-cookie", "a=1"), ("set-cookie", "b=2")], b"");
        let r = ex(200, &[("set-cookie", "b=2"), ("set-cookie", "a=1")], b"");
        assert_eq!(compare(&l, &r, &Rules::default()).verdict, Verdict::Fail);
    }

    #[test]
    fn ignored_header_is_recorded_not_hidden() {
        let r = rules(r#"{"headers":{"ignore":[{"name":"Date","reason":"wall clock"}]}}"#);
        let rep = compare(
            &ex(200, &[("date", "x")], b""),
            &ex(200, &[("date", "y")], b""),
            &r,
        );
        assert_eq!(rep.verdict, Verdict::Pass);
        assert_eq!(rep.applied[0].rule, "ignore_header");
        assert_eq!(rep.applied[0].reason, "wall clock");
    }

    #[test]
    fn dynamic_header_must_exist_and_match_on_both_sides() {
        let r = rules(
            r#"{"headers":{"dynamic":[{"name":"x-ms","pattern":"^[0-9]+$","reason":"duration"}]}}"#,
        );
        assert_eq!(
            compare(
                &ex(200, &[("x-ms", "12")], b""),
                &ex(200, &[("x-ms", "99")], b""),
                &r
            )
            .verdict,
            Verdict::Pass
        );
        assert_eq!(
            compare(
                &ex(200, &[("x-ms", "12")], b""),
                &ex(200, &[("x-ms", "abc")], b""),
                &r
            )
            .verdict,
            Verdict::Fail
        );
        assert_eq!(
            compare(&ex(200, &[("x-ms", "12")], b""), &ex(200, &[], b""), &r).verdict,
            Verdict::Fail
        );
    }

    #[test]
    fn exact_body_reports_first_differing_offset() {
        let rep = compare(
            &ex(200, &[], b"abcdef"),
            &ex(200, &[], b"abcXef"),
            &Rules::default(),
        );
        match &rep.mismatches[0] {
            Mismatch::BodyBytes {
                first_diff_offset, ..
            } => assert_eq!(*first_diff_offset, 3),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_truncated_body_is_a_difference_at_the_end_of_the_shorter_one() {
        let rep = compare(
            &ex(200, &[], b"abc"),
            &ex(200, &[], b"abcd"),
            &Rules::default(),
        );
        match &rep.mismatches[0] {
            Mismatch::BodyBytes {
                first_diff_offset,
                legacy_len,
                rust_len,
                ..
            } => {
                assert_eq!((*first_diff_offset, *legacy_len, *rust_len), (3, 3, 4));
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn normalization_makes_dynamic_bytes_comparable_and_is_reported() {
        let r = rules(
            r#"{"body":{"normalize":[{"pattern":"D:[0-9]{14}","replace":"D:<ts>","reason":"PDF creation date"}]}}"#,
        );
        let rep = compare(
            &ex(200, &[], b"x D:20261117050000 y"),
            &ex(200, &[], b"x D:20261117050007 y"),
            &r,
        );
        assert_eq!(rep.verdict, Verdict::Pass);
        assert_eq!(rep.applied[0].rule, "normalize_body");
        // ...but a real difference outside the normalized span still fails.
        assert_eq!(
            compare(
                &ex(200, &[], b"x D:20261117050000 y"),
                &ex(200, &[], b"z D:20261117050007 y"),
                &r
            )
            .verdict,
            Verdict::Fail
        );
    }

    const JSON_MODE: &str = r#"{"body":{"mode":"json"}}"#;

    #[test]
    fn json_key_order_is_irrelevant_by_default_but_enforced_on_request() {
        let (l, r) = (
            br#"{"a":1,"b":2}"#.as_slice(),
            br#"{"b":2,"a":1}"#.as_slice(),
        );
        assert_eq!(
            compare(&ex(200, &[], l), &ex(200, &[], r), &rules(JSON_MODE)).verdict,
            Verdict::Pass
        );
        let strict = rules(r#"{"body":{"mode":"json","json":{"ordered_keys":true}}}"#);
        let rep = compare(&ex(200, &[], l), &ex(200, &[], r), &strict);
        assert!(
            matches!(rep.mismatches[0], Mismatch::JsonKeyOrder { .. }),
            "{:?}",
            rep.mismatches
        );
    }

    #[test]
    fn json_integer_and_float_are_different_serializations() {
        let rep = compare(
            &ex(200, &[], br#"{"n":1}"#),
            &ex(200, &[], br#"{"n":1.0}"#),
            &rules(JSON_MODE),
        );
        assert_eq!(rep.verdict, Verdict::Fail);
        assert!(matches!(&rep.mismatches[0], Mismatch::JsonValue { path, .. } if path == "$.n"));
    }

    #[test]
    fn json_null_and_missing_are_different() {
        let rep = compare(
            &ex(200, &[], br#"{"a":null}"#),
            &ex(200, &[], br#"{}"#),
            &rules(JSON_MODE),
        );
        assert!(
            matches!(&rep.mismatches[0], Mismatch::JsonMissingInRust { path, .. } if path == "$.a")
        );
        let rep = compare(
            &ex(200, &[], br#"{}"#),
            &ex(200, &[], br#"{"a":null}"#),
            &rules(JSON_MODE),
        );
        assert!(
            matches!(&rep.mismatches[0], Mismatch::JsonExtraInRust { path, .. } if path == "$.a")
        );
    }

    #[test]
    fn json_array_length_and_nested_path_are_reported() {
        let rep = compare(
            &ex(200, &[], br#"{"s":[{"n":"a"},{"n":"b"}]}"#),
            &ex(200, &[], br#"{"s":[{"n":"a"},{"n":"X"},{"n":"c"}]}"#),
            &rules(JSON_MODE),
        );
        assert!(rep.mismatches.iter().any(
            |m| matches!(m, Mismatch::JsonArrayLen { path, legacy: 2, rust: 3 } if path == "$.s")
        ));
        assert!(
            rep.mismatches
                .iter()
                .any(|m| matches!(m, Mismatch::JsonValue { path, .. } if path == "$.s[1].n"))
        );
    }

    #[test]
    fn json_dynamic_path_needs_both_sides_to_satisfy_the_pattern() {
        let r = rules(
            r#"{"body":{"mode":"json","json":{"dynamic_paths":[{"path":"$.token","pattern":"^[A-Za-z0-9._-]{10,}$","reason":"generated"}]}}}"#,
        );
        let ok = compare(
            &ex(200, &[], br#"{"token":"abcdefghij1","k":1}"#),
            &ex(200, &[], br#"{"token":"zzzzzzzzzzz","k":1}"#),
            &r,
        );
        assert_eq!(ok.verdict, Verdict::Pass);
        let bad = compare(
            &ex(200, &[], br#"{"token":"abcdefghij1"}"#),
            &ex(200, &[], br#"{"token":"short"}"#),
            &r,
        );
        assert_eq!(bad.verdict, Verdict::Fail);
        let missing = compare(
            &ex(200, &[], br#"{"token":"abcdefghij1"}"#),
            &ex(200, &[], br#"{}"#),
            &r,
        );
        assert_eq!(
            missing.verdict,
            Verdict::Fail,
            "a dynamic field must still exist"
        );
    }

    #[test]
    fn json_ignore_path_hides_only_that_path() {
        let r = rules(
            r#"{"body":{"mode":"json","json":{"ignore_paths":[{"path":"$.ts","reason":"clock"}]}}}"#,
        );
        assert_eq!(
            compare(
                &ex(200, &[], br#"{"ts":1,"a":1}"#),
                &ex(200, &[], br#"{"ts":2,"a":1}"#),
                &r
            )
            .verdict,
            Verdict::Pass
        );
        assert_eq!(
            compare(
                &ex(200, &[], br#"{"ts":1,"a":1}"#),
                &ex(200, &[], br#"{"ts":2,"a":2}"#),
                &r
            )
            .verdict,
            Verdict::Fail
        );
    }

    #[test]
    fn invalid_json_is_reported_for_the_right_side() {
        let rep = compare(
            &ex(200, &[], b"{}"),
            &ex(200, &[], b"{nope"),
            &rules(JSON_MODE),
        );
        assert!(matches!(
            rep.mismatches[0],
            Mismatch::JsonParse {
                side: Side::Rust,
                ..
            }
        ));
    }

    #[test]
    fn oversized_bodies_fall_back_to_digest_comparison() {
        let mut l = ex(200, &[], b"aaaa");
        let mut r = ex(200, &[], b"aaab");
        l.response.body = Body::from_bytes_with_limit(b"aaaa", 1);
        r.response.body = Body::from_bytes_with_limit(b"aaab", 1);
        assert!(matches!(
            compare(&l, &r, &Rules::default()).mismatches[0],
            Mismatch::BodyDigestOnly { .. }
        ));
        assert_eq!(
            compare(&l, &l.clone(), &Rules::default()).verdict,
            Verdict::Pass
        );
    }

    #[test]
    fn report_renders_and_serializes() {
        let rep = compare(&ex(200, &[], b"a"), &ex(201, &[], b"b"), &Rules::default());
        let text = rep.render_text();
        assert!(text.starts_with("[FAIL] s"), "{text}");
        assert!(text.contains("status: legacy 200 != rust 201"));
        let json: Value = serde_json::from_str(&rep.to_json()).unwrap();
        assert_eq!(json["verdict"], "fail");
        assert_eq!(json["mismatches"][0]["kind"], "status");
    }
}
