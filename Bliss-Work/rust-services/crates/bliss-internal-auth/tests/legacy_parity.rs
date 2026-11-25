//! `matches` against the REAL Python `internal_token_matches` and the REAL Go `internalauth.Matches`
//! over 2,324 (provided, expected) pairs: empty values, case, whitespace, NUL bytes, combining
//! characters, near-misses of every length, 4 KiB secrets. Regenerate with `tests/gen_goldens.sh`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use bliss_internal_auth::matches;
use serde_json::Value;

#[test]
fn agrees_with_the_real_python_and_go_implementations_on_every_pair() {
    let g: Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/tests/data/matches_golden.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    let (pairs, py, go) = (
        g["pairs"].as_array().unwrap(),
        g["python"].as_array().unwrap(),
        g["go"].as_array().unwrap(),
    );
    assert!(pairs.len() == 2324, "{}", pairs.len());
    assert_eq!(
        py, go,
        "the two legacy implementations must agree with each other"
    );
    let mut accepted = 0;
    for ((pair, p), g) in pairs.iter().zip(py).zip(go) {
        let (provided, expected) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        let want = p.as_bool().unwrap();
        assert_eq!(want, g.as_bool().unwrap());
        // Python takes `str | None`; an empty string and None are the same refusal.
        assert_eq!(
            matches(Some(provided), expected),
            want,
            "({provided:?}, {expected:?})"
        );
        assert_eq!(
            matches(
                if provided.is_empty() {
                    None
                } else {
                    Some(provided)
                },
                expected
            ),
            want
        );
        accepted += usize::from(want);
    }
    assert!(
        accepted > 300 && accepted < pairs.len(),
        "corpus must contain both outcomes, {accepted} accepted"
    );
}
