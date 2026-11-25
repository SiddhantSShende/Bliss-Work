//! `kafka.Hash{}` from segmentio/kafka-go v0.4.48, with the default FNV-1a 32-bit hasher:
//!
//! ```go
//! partition := int32(hasher.Sum32()) % int32(len(partitions))
//! if partition < 0 { partition = -partition }
//! ```
//!
//! The `int32` cast matters: it makes about half of all keys hash negative first.

/// FNV-1a, 32 bit (Go `hash/fnv` `New32a`).
pub fn fnv1a_32(data: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in data {
        h ^= u32::from(*b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// The partition kafka-go's `Hash` balancer picks for `key` when the topic has `partitions`
/// partitions numbered `0..partitions`. `partitions` must be at least 1.
pub fn hash_partition(key: &[u8], partitions: usize) -> i32 {
    let n = i32::try_from(partitions.max(1)).unwrap_or(i32::MAX);
    #[allow(clippy::cast_possible_wrap)] // the wrap IS the contract: Go's int32(uint32)
    let h = fnv1a_32(key) as i32;
    let p = h.wrapping_rem(n);
    if p < 0 { -p } else { p }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_published_vectors() {
        // From the FNV reference test suite.
        for (input, want) in [
            ("", 0x811c_9dc5_u32),
            ("a", 0xe40c_292c),
            ("b", 0xe70c_2de5),
            ("foobar", 0xbf9c_f968),
            ("foo", 0xa9f3_7ed7),
        ] {
            assert_eq!(fnv1a_32(input.as_bytes()), want, "{input:?}");
        }
    }

    #[test]
    fn negative_hashes_are_negated_not_wrapped() {
        // fnv1a("a") = 0xe40c292c is negative as an int32; `%` keeps the sign, then it is negated.
        let h = fnv1a_32(b"a") as i32;
        assert!(h < 0);
        assert_eq!(hash_partition(b"a", 6), (h % 6).abs());
    }

    #[test]
    fn single_partition_is_always_zero() {
        for k in ["", "a", "some-long-key"] {
            assert_eq!(hash_partition(k.as_bytes(), 1), 0);
        }
    }
}
