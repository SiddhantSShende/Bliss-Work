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

/// Which legacy producer's key-to-partition mapping a [`crate::producer::Producer`] reproduces. The mapping is part of
/// the per-key ordering contract during a mixed rollout or a rollback, so it must match the service being replaced:
/// Go services (kafka-go `Hash`) use [`Partitioner::KafkaGoHash`] (the default); Python services (aiokafka
/// `DefaultPartitioner`) use [`Partitioner::Murmur2`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Partitioner {
    #[default]
    KafkaGoHash,
    Murmur2,
}

impl Partitioner {
    pub fn partition(self, key: &[u8], partitions: usize) -> i32 {
        match self {
            Self::KafkaGoHash => hash_partition(key, partitions),
            Self::Murmur2 => murmur2_partition(key, partitions),
        }
    }
}

/// Kafka's Java `Utils.murmur2` (seed 0x9747b28c), as used by aiokafka's `DefaultPartitioner`. Returns the signed
/// 32-bit value the Java client produces.
pub fn murmur2(data: &[u8]) -> i32 {
    const M: u32 = 0x5bd1_e995;
    const R: u32 = 24;
    let length = data.len();
    let mut h: u32 = 0x9747_b28c ^ (length as u32);
    let (blocks, tail) = data.as_chunks::<4>();
    for block in blocks {
        let mut k = u32::from_le_bytes(*block);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    if tail.len() >= 3 {
        h ^= u32::from(tail[2]) << 16;
    }
    if tail.len() >= 2 {
        h ^= u32::from(tail[1]) << 8;
    }
    if !tail.is_empty() {
        h ^= u32::from(tail[0]);
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^= h >> 15;
    #[allow(clippy::cast_possible_wrap)] // Java returns the signed value
    {
        h as i32
    }
}

/// aiokafka `DefaultPartitioner` for a keyed record: `(murmur2(key) & 0x7fffffff) % partitions`.
pub fn murmur2_partition(key: &[u8], partitions: usize) -> i32 {
    let n = i64::try_from(partitions.max(1)).unwrap_or(i64::MAX);
    let positive = i64::from(murmur2(key) & 0x7fff_ffff);
    i32::try_from(positive % n).unwrap_or(0)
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

    #[test]
    fn murmur2_matches_the_kafka_reference_vectors() {
        for (input, want) in [
            ("21", -973_932_308_i32),
            ("foobar", -790_332_482),
            ("abc", 479_470_107),
            ("a-little-bit-long-string", -985_981_536),
            ("a-little-bit-longer-string", -1_486_304_829),
        ] {
            assert_eq!(murmur2(input.as_bytes()), want, "{input:?}");
        }
    }

    #[test]
    fn murmur2_partitions_match_aiokafka_for_known_uuid_keys() {
        let a1 = b"a0000000-0000-4000-8000-0000000000a1";
        let a2 = b"a0000000-0000-4000-8000-0000000000a2";
        assert_eq!(
            (murmur2_partition(a1, 3), murmur2_partition(a1, 12)),
            (2, 11)
        );
        assert_eq!(
            (murmur2_partition(a2, 3), murmur2_partition(a2, 12)),
            (1, 1)
        );
    }
}
