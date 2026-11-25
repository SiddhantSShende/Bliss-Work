//! Blind index: `HMAC-SHA256(key, normalize(value))` for equality lookup on encrypted
//! columns (login by email). `normalize` is CPython's `value.strip().lower()`, which
//! matches PostgreSQL `citext` semantics closely enough for the existing data - and
//! must stay EXACTLY that, or every stored index stops matching.

use hmac::{Hmac, Mac};
use sha2::Sha256;

use crate::key::BlindIndexKey;
use crate::unicode_pin::UNASSIGNED;

/// CPython `str.isspace()`: Unicode White_Space plus U+001C..U+001F (which CPython
/// treats as whitespace and Rust's `char::is_whitespace` does not).
fn py_isspace(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Is `c` unassigned in the legacy interpreter's Unicode database (15.1)?
fn is_unassigned_in_legacy(c: char) -> bool {
    let cp = c as u32;
    UNASSIGNED
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `str.lower()` as the LEGACY interpreter computes it.
///
/// Rust's `to_lowercase` is the same full Unicode mapping (special cases such as
/// U+0130 and the final-sigma rule included) but from a NEWER Unicode table: a
/// character added after 15.1 gets lowercased here and is left alone by CPython 3.13.
/// A blind index is a stored login lookup, so that skew would silently strand such a
/// value; those characters are therefore shielded from the mapping. They are swapped
/// for U+0001 (neither Cased nor Case_Ignorable - exactly how the legacy tables treat
/// an unassigned character, so the final-sigma context is judged identically) and put
/// back afterwards, in order.
fn py_lower(s: &str) -> String {
    if !s.chars().any(is_unassigned_in_legacy) {
        return s.to_lowercase();
    }
    let mut slots = Vec::new();
    let masked: String = s
        .chars()
        .map(|c| {
            if c == '\u{1}' || is_unassigned_in_legacy(c) {
                slots.push(c);
                '\u{1}'
            } else {
                c
            }
        })
        .collect();
    let mut originals = slots.into_iter();
    masked
        .to_lowercase()
        .chars()
        .map(|c| {
            if c == '\u{1}' {
                originals.next().unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// `value.strip().lower()`.
pub fn normalize(value: &str) -> String {
    py_lower(value.trim_matches(py_isspace))
}

pub fn blind_index(key: &BlindIndexKey, value: &str) -> [u8; 32] {
    // HMAC accepts a key of any length, so construction cannot fail.
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    mac.update(normalize(value).as_bytes());
    mac.finalize().into_bytes().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> BlindIndexKey {
        BlindIndexKey::from_raw(&[b'x'; 32]).unwrap()
    }

    #[test]
    fn deterministic_and_normalised() {
        let k = key();
        assert_eq!(
            blind_index(&k, "User@Example.com"),
            blind_index(&k, "  user@example.com  ")
        );
        assert_ne!(blind_index(&k, "a@b.com"), blind_index(&k, "c@d.com"));
        assert_eq!(blind_index(&k, "a@b.com").len(), 32);
    }

    #[test]
    fn a_different_key_gives_a_different_index() {
        let other = BlindIndexKey::from_raw(&[b'y'; 32]).unwrap();
        assert_ne!(
            blind_index(&key(), "a@b.com"),
            blind_index(&other, "a@b.com")
        );
    }

    fn pyref() -> serde_json::Value {
        serde_json::from_str(include_str!("../tests/data/py_unicode.json")).unwrap()
    }

    #[test]
    fn the_pin_was_generated_from_the_legacy_interpreters_unicode() {
        assert_eq!(crate::unicode_pin::UNICODE_VERSION, "15.1.0");
        assert_eq!(pyref()["unidata_version"], "15.1.0");
    }

    #[test]
    fn isspace_agrees_with_cpython_for_every_code_point() {
        let want: std::collections::BTreeSet<u32> = pyref()["isspace"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let got: std::collections::BTreeSet<u32> = (0..=0x10FFFFu32)
            .filter_map(char::from_u32)
            .filter(|c| py_isspace(*c))
            .map(|c| c as u32)
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn lower_agrees_with_cpython_for_every_single_code_point() {
        let reference = pyref();
        let table = reference["lower"].as_object().unwrap();
        let mut checked = 0u32;
        for cp in 0..=0x10FFFFu32 {
            let Some(c) = char::from_u32(cp) else {
                continue;
            };
            let want = table
                .get(&cp.to_string())
                .map_or_else(|| c.to_string(), |v| v.as_str().unwrap().to_owned());
            assert_eq!(py_lower(&c.to_string()), want, "U+{cp:04X}");
            checked += 1;
        }
        assert_eq!(checked, 0x110000 - 0x800);
    }

    #[test]
    fn code_points_added_after_unicode_15_1_are_left_alone_like_the_legacy_interpreter_does() {
        // U+1C89 CYRILLIC CAPITAL LETTER TJE is assigned (with a lowercase) in Unicode 16.
        assert_eq!(normalize("\u{1c89}"), "\u{1c89}");
        assert_eq!(normalize("A\u{1c89}B"), "a\u{1c89}b");
    }

    #[test]
    fn the_final_sigma_rule_is_context_sensitive_and_unaffected_by_shielded_characters() {
        assert_eq!(normalize("\u{391}\u{3a3}"), "\u{3b1}\u{3c2}");
        assert_eq!(normalize("\u{391}\u{3a3}\u{391}"), "\u{3b1}\u{3c3}\u{3b1}");
        assert_eq!(normalize("\u{3a3}"), "\u{3c3}");
        // an unassigned (shielded) neighbour is NOT a cased letter, so the sigma is still final
        assert_eq!(
            normalize("\u{391}\u{3a3}\u{1c89}"),
            "\u{3b1}\u{3c2}\u{1c89}"
        );
        // a genuine U+0001 in the input survives the masking round trip, in place
        assert_eq!(normalize("A\u{1}B\u{1c89}\u{1}C"), "a\u{1}b\u{1c89}\u{1}c");
    }

    #[test]
    fn strip_matches_cpython_including_the_separator_controls() {
        for c in [
            '\u{1c}', '\u{1d}', '\u{1e}', '\u{1f}', '\u{85}', '\u{a0}', '\u{2003}', '\u{3000}',
            '\t', '\n', '\r', '\u{b}', '\u{c}',
        ] {
            assert_eq!(normalize(&format!("{c}a{c}")), "a", "U+{:04X}", c as u32);
        }
        // not whitespace in either language
        for c in ['\u{200b}', '\u{feff}', '\u{180e}'] {
            assert_eq!(
                normalize(&format!("{c}a")),
                format!("{c}a"),
                "U+{:04X}",
                c as u32
            );
        }
    }
}
